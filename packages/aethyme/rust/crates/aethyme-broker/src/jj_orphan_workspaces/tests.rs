use super::*;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::process::Command;

/// A host described by sets: present paths, owned paths, unmounted roots.
#[derive(Default)]
struct FakeProbe {
    present: RefCell<BTreeSet<PathBuf>>,
    owned: BTreeSet<PathBuf>,
    unmounted: BTreeSet<PathBuf>,
}

impl Probe for FakeProbe {
    fn volume_mounted(&self, path: &Path) -> bool {
        !self.unmounted.iter().any(|root| path.starts_with(root))
    }
    fn working_copy_present(&self, path: &Path) -> bool {
        self.present.borrow().contains(path)
    }
    fn owned_by_session(&self, path: &Path) -> bool {
        self.owned.contains(path)
    }
}

/// Records each locked batch; `before_decide` runs as the lock is taken.
/// The re-read listing is `listing`, or the planned orphans unchanged.
#[derive(Default)]
struct FakeForgetter {
    batches: Vec<Vec<String>>,
    fail: bool,
    before_decide: Option<Box<dyn FnMut()>>,
    listing: Option<Vec<RecordedWorkspace>>,
    owned: Vec<PathBuf>,
}

impl FakeForgetter {
    /// A forgetter whose re-read listing is the planned orphans unchanged.
    fn mirroring(report: &JjOrphanWorkspaceReport) -> Self {
        Self {
            listing: Some(
                report
                    .orphans
                    .iter()
                    .map(|orphan| RecordedWorkspace {
                        name: orphan.name.clone(),
                        root: Some(orphan.path.clone()),
                    })
                    .collect(),
            ),
            ..Self::default()
        }
    }
}

impl Forgetter for FakeForgetter {
    fn forget_locked(
        &mut self,
        decide: &mut dyn FnMut(&Fresh) -> Vec<String>,
    ) -> Result<Vec<String>, String> {
        if let Some(hook) = self.before_decide.as_mut() {
            hook();
        }
        let fresh = Fresh::new(self.listing.clone().unwrap_or_default(), self.owned.clone());
        let names = decide(&fresh);
        if self.fail {
            return Err("jj failed".into());
        }
        if !names.is_empty() {
            self.batches.push(names.clone());
        }
        Ok(names)
    }
}

fn ws(name: &str, root: &str) -> RecordedWorkspace {
    RecordedWorkspace {
        name: name.into(),
        root: Some(PathBuf::from(root)),
    }
}

fn far_deadline() -> Instant {
    Instant::now() + Duration::from_secs(600)
}

// --- The orphan predicate --------------------------------------------------

#[test]
fn a_missing_directory_nobody_owns_is_an_orphan() {
    let probe = FakeProbe::default();
    assert_eq!(judge(&ws("gone", "/pool/gone"), &probe), Verdict::Forget);
}

#[test]
fn a_present_working_copy_is_kept() {
    let probe = FakeProbe::default();
    probe.present.borrow_mut().insert("/pool/here".into());
    assert_eq!(
        judge(&ws("here", "/pool/here"), &probe),
        Verdict::Keep("present")
    );
}

#[test]
fn a_directory_on_an_unmounted_volume_is_kept() {
    let probe = FakeProbe {
        unmounted: BTreeSet::from([PathBuf::from("/Volumes/away")]),
        ..FakeProbe::default()
    };
    assert_eq!(
        judge(&ws("away", "/Volumes/away/pool/away"), &probe),
        Verdict::Keep("volume_unmounted")
    );
}

#[test]
fn a_path_a_live_session_owns_is_kept() {
    let probe = FakeProbe {
        owned: BTreeSet::from([PathBuf::from("/pool/parked")]),
        ..FakeProbe::default()
    };
    assert_eq!(
        judge(&ws("parked", "/pool/parked"), &probe),
        Verdict::Keep("owned_by_session")
    );
}

#[test]
fn the_default_workspace_is_never_an_orphan() {
    let probe = FakeProbe::default();
    assert_eq!(
        judge(&ws("default", "/pool/missing-default"), &probe),
        Verdict::Keep("default")
    );
}

#[test]
fn a_workspace_without_an_absolute_path_is_kept() {
    let probe = FakeProbe::default();
    let unnamed = RecordedWorkspace {
        name: "x".into(),
        root: None,
    };
    assert_eq!(judge(&unnamed, &probe), Verdict::Keep("no_recorded_path"));
    assert_eq!(
        judge(&ws("x", "relative/x"), &probe),
        Verdict::Keep("relative_path")
    );
}

#[test]
fn one_unmounted_volume_skips_the_whole_pass() {
    let probe = FakeProbe {
        unmounted: BTreeSet::from([PathBuf::from("/Volumes/away")]),
        ..FakeProbe::default()
    };
    let mut report = JjOrphanWorkspaceReport::default();
    plan(
        &[ws("gone", "/pool/gone"), ws("away", "/Volumes/away/w")],
        &probe,
        &mut report,
    );
    assert_eq!(report.skipped.as_deref(), Some("volume_unmounted"));
    assert!(report.orphans.is_empty(), "{report:?}");
    let mut forgetter = FakeForgetter::mirroring(&report);
    forget_orphans(&probe, &mut forgetter, 100, far_deadline(), &mut report);
    assert!(forgetter.batches.is_empty());
}

#[test]
fn volume_roots_are_the_mount_points_of_removable_volumes() {
    assert_eq!(
        volume_root(Path::new("/Volumes/T7/Application Support/pool/w")),
        PathBuf::from("/Volumes/T7")
    );
    assert_eq!(
        volume_root(Path::new("/mnt/data/w")),
        PathBuf::from("/mnt/data")
    );
    assert_eq!(
        volume_root(Path::new("/media/me/disk/w")),
        PathBuf::from("/media/me/disk")
    );
    assert_eq!(
        volume_root(Path::new("/run/media/me/disk/w")),
        PathBuf::from("/run/media/me/disk")
    );
    assert_eq!(
        volume_root(Path::new("/Users/me/pool/w")),
        PathBuf::from("/")
    );
    assert!(volume_root_mounted(Path::new("/")));
    assert!(!volume_root_mounted(Path::new(
        "/Volumes/aethyme-test-volume-that-is-not-mounted"
    )));
    // A directory on the parent's device is a leftover mount point.
    let leftover = tempfile::tempdir().unwrap();
    let stub = leftover.path().join("stub");
    std::fs::create_dir(&stub).unwrap();
    assert!(!volume_root_mounted(&stub));
}

#[test]
fn the_host_probe_matches_a_session_path_through_a_symlinked_parent() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let probe = HostProbe::new([link.join("ws")]);
    assert!(probe.owned_by_session(&real.canonicalize().unwrap().join("ws")));
    assert!(!probe.owned_by_session(&real.join("other")));
    // A directory without `.jj` has no working copy; one with it has.
    assert!(!probe.working_copy_present(&real.join("ws")));
    assert!(!probe.working_copy_present(&real));
    std::fs::create_dir_all(real.join(".jj").join("working_copy")).unwrap();
    assert!(probe.working_copy_present(&real));
}

// --- Batches, cap and the re-check under the lock --------------------------

fn orphans(count: usize) -> Vec<RecordedWorkspace> {
    (0..count)
        .map(|index| ws(&format!("w{index:03}"), &format!("/pool/w{index:03}")))
        .collect()
}

#[test]
fn orphans_are_forgotten_in_batches_and_the_pass_stops_at_its_cap() {
    let probe = FakeProbe::default();
    let mut report = JjOrphanWorkspaceReport::default();
    plan(&orphans(70), &probe, &mut report);
    assert_eq!(report.orphans.len(), 70);
    let mut forgetter = FakeForgetter::mirroring(&report);
    forget_orphans(&probe, &mut forgetter, 60, far_deadline(), &mut report);
    let sizes: Vec<usize> = forgetter.batches.iter().map(Vec::len).collect();
    assert_eq!(sizes, [BATCH, BATCH, 10]);
    assert_eq!(report.forgotten.len(), 60);
    assert_eq!(report.forget_batches, 3);
    assert_eq!(report.kept_by_reason.get("pass_cap"), Some(&10));
    assert_eq!(report.skipped.as_deref(), Some("pass_cap"));
}

#[test]
fn a_directory_that_reappears_before_the_forget_is_kept() {
    let probe = std::rc::Rc::new(FakeProbe::default());
    let mut report = JjOrphanWorkspaceReport::default();
    plan(
        &[ws("back", "/pool/back"), ws("gone", "/pool/gone")],
        probe.as_ref(),
        &mut report,
    );
    assert_eq!(report.orphans.len(), 2);
    // A start materializes `back` again before the lane takes the lock.
    let reappear = std::rc::Rc::clone(&probe);
    let mut forgetter = FakeForgetter {
        before_decide: Some(Box::new(move || {
            reappear.present.borrow_mut().insert("/pool/back".into());
        })),
        ..FakeForgetter::mirroring(&report)
    };
    forget_orphans(
        probe.as_ref(),
        &mut forgetter,
        100,
        far_deadline(),
        &mut report,
    );
    assert_eq!(forgetter.batches, [vec!["gone".to_string()]]);
    assert_eq!(report.forgotten, ["gone"]);
    assert_eq!(report.kept_by_reason.get("present"), Some(&1));
}

#[test]
fn a_failed_forget_stops_the_pass_and_is_reported() {
    let probe = FakeProbe::default();
    let mut report = JjOrphanWorkspaceReport::default();
    plan(&orphans(30), &probe, &mut report);
    let mut forgetter = FakeForgetter {
        fail: true,
        ..FakeForgetter::mirroring(&report)
    };
    forget_orphans(&probe, &mut forgetter, 100, far_deadline(), &mut report);
    assert!(report.forgotten.is_empty());
    assert_eq!(report.skipped.as_deref(), Some("forget_failed"));
    assert_eq!(report.kept_by_reason.get("forget_failed"), Some(&30));
    assert_eq!(report.error.as_deref(), Some("jj failed"));
}

#[test]
fn a_spent_budget_forgets_nothing_more() {
    let probe = FakeProbe::default();
    let mut report = JjOrphanWorkspaceReport::default();
    plan(&orphans(3), &probe, &mut report);
    let mut forgetter = FakeForgetter::mirroring(&report);
    forget_orphans(&probe, &mut forgetter, 100, Instant::now(), &mut report);
    assert!(forgetter.batches.is_empty());
    assert_eq!(report.skipped.as_deref(), Some("pass_budget"));
}

#[test]
fn a_name_re_added_at_another_path_mid_pass_is_kept() {
    let probe = FakeProbe::default();
    let mut report = JjOrphanWorkspaceReport::default();
    plan(
        &[ws("reused", "/pool/old"), ws("gone", "/pool/gone")],
        &probe,
        &mut report,
    );
    assert_eq!(report.orphans.len(), 2);
    // A start forgot the stale `reused` and added it again elsewhere.
    probe.present.borrow_mut().insert("/pool/new".into());
    let mut forgetter = FakeForgetter {
        listing: Some(vec![ws("reused", "/pool/new"), ws("gone", "/pool/gone")]),
        ..FakeForgetter::default()
    };
    forget_orphans(&probe, &mut forgetter, 100, far_deadline(), &mut report);
    assert_eq!(forgetter.batches, [vec!["gone".to_string()]]);
    assert_eq!(report.kept_by_reason.get("changed_since_listing"), Some(&1));
}

#[test]
fn a_name_gone_from_the_view_or_a_path_a_session_took_meanwhile_is_kept() {
    let probe = FakeProbe::default();
    let mut report = JjOrphanWorkspaceReport::default();
    plan(
        &[
            ws("forgotten", "/pool/f"),
            ws("taken", "/pool/t"),
            ws("gone", "/pool/g"),
        ],
        &probe,
        &mut report,
    );
    let mut forgetter = FakeForgetter {
        listing: Some(vec![ws("taken", "/pool/t"), ws("gone", "/pool/g")]),
        owned: vec![PathBuf::from("/pool/t")],
        ..FakeForgetter::default()
    };
    forget_orphans(&probe, &mut forgetter, 100, far_deadline(), &mut report);
    assert_eq!(forgetter.batches, [vec!["gone".to_string()]]);
    assert_eq!(report.kept_by_reason.get("no_longer_listed"), Some(&1));
    assert_eq!(report.kept_by_reason.get("owned_by_session"), Some(&1));
}

#[test]
fn an_unreadable_path_counts_as_present() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let locked = dir.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let probe = HostProbe::new(Vec::<PathBuf>::new());
    let inside = locked.join("ws");
    let denied = std::fs::symlink_metadata(&inside)
        .is_err_and(|error| error.kind() != std::io::ErrorKind::NotFound);
    let present = probe.working_copy_present(&inside);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    if !denied {
        eprintln!("skipped: permissions are not enforced for this user");
        return;
    }
    assert!(present, "an EACCES must not read as a missing directory");
}

// --- Configuration ----------------------------------------------------------

#[test]
fn the_key_is_on_by_default_and_false_or_zero_turns_it_off() {
    assert_eq!(parse_per_pass(None), Ok(DEFAULT_PER_PASS));
    assert_eq!(
        parse_per_pass(Some(&toml::Value::Boolean(true))),
        Ok(DEFAULT_PER_PASS)
    );
    assert_eq!(parse_per_pass(Some(&toml::Value::Boolean(false))), Ok(0));
    assert_eq!(parse_per_pass(Some(&toml::Value::Integer(0))), Ok(0));
    assert_eq!(parse_per_pass(Some(&toml::Value::Integer(50))), Ok(50));
    assert!(parse_per_pass(Some(&toml::Value::Integer(-1))).is_err());
    assert!(parse_per_pass(Some(&toml::Value::String("yes".into()))).is_err());
    let policy = crate::AutoCleanupPolicy::from_config_toml(
        Path::new("config.toml"),
        "[cleanup]\nforget_orphan_jj_workspaces = 0\n",
    );
    assert!(policy.is_ok(), "{policy:?}");
    assert!(
        crate::AutoCleanupPolicy::from_config_toml(
            Path::new("config.toml"),
            "[cleanup]\nforget_orphan_jj_workspaces = \"no\"\n",
        )
        .is_err()
    );
}

#[test]
fn the_listing_parses_names_and_roots() {
    assert_eq!(
        parse_listing("default\t/r\nw 1\t/p/w 1\nbare\n\n"),
        vec![
            ws("default", "/r"),
            ws("w 1", "/p/w 1"),
            RecordedWorkspace {
                name: "bare".into(),
                root: None,
            },
        ]
    );
}

// --- Real JJ -------------------------------------------------------------

/// The real `jj` to test with: `AETHYME_TEST_REAL_JJ` (CI keeps its pinned
/// binary off PATH) or `jj` on PATH; `None` skips. `AETHYME_REQUIRE_JJ=1`
/// turns the skip into a failure, so a host that should run these cannot
/// pass them silently.
fn real_jj_or_skip() -> Option<PathBuf> {
    let candidate = std::env::var_os("AETHYME_TEST_REAL_JJ")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .map(|dir| dir.join("jj"))
                .find(|path| path.is_file())
        });
    let found = candidate.filter(|jj| {
        Command::new(jj)
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
    });
    if found.is_some() {
        return found;
    }
    assert!(
        std::env::var_os("AETHYME_REQUIRE_JJ").is_none(),
        "AETHYME_REQUIRE_JJ is set but jj is not installed"
    );
    eprintln!("skipped: jj is not installed on this host (set AETHYME_REQUIRE_JJ=1 to require it)");
    None
}

/// Run one test of this module again in a child whose PATH starts with
/// `bin`; `true` in the child itself.
fn in_child_with_path(test: &str, bin: &Path, marker: &str) -> bool {
    if std::env::var_os(marker).is_some() {
        return true;
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let paths = std::iter::once(bin.to_path_buf()).chain(std::env::split_paths(&path));
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("jj_orphan_workspaces::tests::{test}"),
            "--nocapture",
        ])
        .env(marker, "1")
        .env("PATH", std::env::join_paths(paths).unwrap())
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
    false
}

fn run(dir: &Path, program: &str, args: &[&str]) -> String {
    let output = Command::new(program)
        .args(args)
        .current_dir(dir)
        .env("JJ_USER", "Fixture")
        .env("JJ_EMAIL", "fixture@example.invalid")
        // A CI runner has no global git identity: `git commit` needs one.
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn workspace_names(root: &Path) -> Vec<String> {
    run(
        root,
        "jj",
        &[
            "--ignore-working-copy",
            "workspace",
            "list",
            "-T",
            "name ++ \"\\n\"",
        ],
    )
    .lines()
    .map(str::to_string)
    .collect()
}

#[test]
fn a_real_pass_forgets_only_the_workspace_whose_directory_is_gone() {
    // The code under test runs `jj` from PATH: expose the real one there.
    let bin = tempfile::tempdir().unwrap();
    if std::env::var_os("AETHYME_TEST_REAL_PASS_CHILD").is_none() {
        let Some(jj) = real_jj_or_skip() else { return };
        std::os::unix::fs::symlink(jj.canonicalize().unwrap(), bin.path().join("jj")).unwrap();
    }
    if !in_child_with_path(
        "a_real_pass_forgets_only_the_workspace_whose_directory_is_gone",
        bin.path(),
        "AETHYME_TEST_REAL_PASS_CHILD",
    ) {
        return;
    }
    let owner = tempfile::tempdir().unwrap();
    let base = owner.path().canonicalize().unwrap();
    let root = base.join("repository");
    std::fs::create_dir_all(&root).unwrap();
    run(&root, "git", &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n").unwrap();
    std::fs::write(root.join("base.txt"), "base\n").unwrap();
    run(&root, "git", &["add", ".gitignore", "base.txt"]);
    run(&root, "git", &["commit", "-qm", "fixture"]);
    aethyme_testkit::ensure_origin(&root);
    run(&root, "jj", &["git", "init", "--colocate"]);
    for name in [
        "kept-one",
        "gone",
        "kept-two",
        "closed-owner",
        "open-owner",
        "parked-owner",
        "retired-owner",
        "reused-plain",
    ] {
        let path = base.join(name);
        run(
            &root,
            "jj",
            &[
                "workspace",
                "add",
                "--name",
                name,
                "--colocate",
                path.to_str().unwrap(),
            ],
        );
    }
    // Every directory but the two kept ones is gone. Only an open session
    // whose checkout is neither parked nor retired still owns its missing
    // path: a closed session's checkout is only ever removed, and a parked
    // or retired one comes back as a plain Git worktree without `.jj`.
    for name in [
        "gone",
        "closed-owner",
        "open-owner",
        "parked-owner",
        "retired-owner",
    ] {
        std::fs::remove_dir_all(base.join(name)).unwrap();
    }
    // A checkout path a later session reused as a plain Git worktree: the
    // directory is there, JJ's working copy is not.
    std::fs::remove_dir_all(base.join("reused-plain").join(".jj")).unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    let mut register = |name: &str| {
        broker
            .store()
            .register_session(&crate::NewSession {
                worktree_path: base.join(name).to_string_lossy().into_owned(),
                branch: format!("agent/{name}"),
                origin: crate::SessionOrigin::Spawned,
                task: Some(name.into()),
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap()
    };
    let closed = register("closed-owner");
    register("open-owner");
    let parked = register("parked-owner");
    let retired = register("retired-owner");
    broker
        .store()
        .set_session_status(closed.id, crate::SessionStatus::Closed, None)
        .unwrap();
    broker
        .store()
        .set_session_status(parked.id, crate::SessionStatus::Stale, None)
        .unwrap();
    broker
        .store()
        .meta_set(
            "checkout_park.parked",
            &serde_json::json!({
                parked.id.to_string(): {
                    "branch": "agent/parked-owner",
                    "head": "0000000000000000000000000000000000000000",
                    "path": base.join("parked-owner"),
                    "parked_at_ms": 1,
                }
            })
            .to_string(),
        )
        .unwrap();
    broker
        .store()
        .meta_set(
            "checkout_retirement.trashed_sessions",
            &format!("[{}]", retired.id),
        )
        .unwrap();

    let dry = broker.jj_orphan_workspace_report();
    assert!(dry.dry_run && dry.forgotten.is_empty(), "{dry:?}");
    assert_eq!(
        dry.orphans
            .iter()
            .map(|o| o.name.as_str())
            .collect::<Vec<_>>(),
        [
            "closed-owner",
            "gone",
            "parked-owner",
            "retired-owner",
            "reused-plain"
        ],
        "{dry:?}"
    );
    assert_eq!(dry.examined, 9);
    assert_eq!(dry.kept_by_reason.get("present"), Some(&2));
    assert_eq!(dry.kept_by_reason.get("owned_by_session"), Some(&1));
    assert!(workspace_names(&root).contains(&"gone".to_string()));

    // A pending edit in the main checkout: the forget must not snapshot it.
    std::fs::write(root.join("base.txt"), "edited, not yet snapshotted\n").unwrap();
    let default_commit = || {
        run(
            &root,
            "jj",
            &[
                "--ignore-working-copy",
                "log",
                "--no-graph",
                "-r",
                "default@",
                "-T",
                "commit_id",
            ],
        )
    };
    let before = default_commit();
    let report = broker.run_jj_orphan_workspace_lane().expect("a pass runs");
    assert_eq!(
        default_commit(),
        before,
        "the forget snapshotted the main checkout"
    );
    assert_eq!(
        report.forgotten,
        [
            "closed-owner",
            "gone",
            "parked-owner",
            "retired-owner",
            "reused-plain"
        ],
        "{report:?}"
    );
    assert_eq!(report.forget_batches, 1);
    assert_eq!(
        workspace_names(&root),
        ["default", "kept-one", "kept-two", "open-owner"]
    );
    for name in ["kept-one", "kept-two"] {
        run(&base.join(name), "jj", &["st"]);
    }
    assert!(run(&root, "jj", &["st"]).contains("base.txt"));
    // Not due again right away; nothing is left to forget anyway.
    assert!(broker.run_jj_orphan_workspace_lane().is_none());

    // The forget made when a checkout is removed (cleanup, retirement) runs
    // the real command line too, and never snapshots the pending edit in
    // the main checkout either (`jj st` above snapshotted the first one).
    std::fs::write(root.join("base.txt"), "edited again, not snapshotted\n").unwrap();
    let before = default_commit();
    crate::vcs::VcsBackend::JjColocated
        .forget_session_workspace_by_branch(&root, "agent/kept-one")
        .unwrap();
    assert_eq!(
        default_commit(),
        before,
        "the removal forget snapshotted the main checkout"
    );
    assert_eq!(
        workspace_names(&root),
        ["default", "kept-two", "open-owner"]
    );
}

#[test]
fn the_lane_is_off_with_false_or_zero() {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(root.join(".jj")).unwrap();
    run(&root, "git", &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n/.jj/\n").unwrap();
    run(&root, "git", &["add", ".gitignore"]);
    run(&root, "git", &["commit", "-qm", "fixture"]);
    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(&root).unwrap();
    for off in ["false", "0"] {
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/config.toml"),
            format!("[cleanup]\nforget_orphan_jj_workspaces = {off}\n"),
        )
        .unwrap();
        assert_eq!(configured_per_pass(&root), 0);
        assert!(broker.run_jj_orphan_workspace_lane().is_none());
    }
}

// --- Removal never waits on a failed forget ---------------------------------

/// A checkout's removal goes on when its `jj workspace forget` fails: Git
/// removes it, and the failure is counted for the orphan lane to repair.
/// Runs in a child with a failing `jj` first on PATH so other tests keep
/// theirs.
#[test]
fn a_failed_forget_does_not_keep_a_removed_checkout() {
    use std::os::unix::fs::PermissionsExt as _;
    let bin = tempfile::tempdir().unwrap();
    let jj = bin.path().join("jj");
    std::fs::write(&jj, "#!/bin/sh\necho 'forget refused' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&jj, std::fs::Permissions::from_mode(0o700)).unwrap();
    if !in_child_with_path(
        "a_failed_forget_does_not_keep_a_removed_checkout",
        bin.path(),
        "AETHYME_TEST_FAILING_JJ_FORGET",
    ) {
        return;
    }
    let owner = tempfile::tempdir().unwrap();
    let base = owner.path().canonicalize().unwrap();
    let root = base.join("repository");
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    run(&root, "git", &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n").unwrap();
    std::fs::write(root.join("base.txt"), "base\n").unwrap();
    run(&root, "git", &["add", ".gitignore", "base.txt"]);
    run(&root, "git", &["commit", "-qm", "fixture"]);
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[vcs]\nbackend = \"jj\"\n",
    )
    .unwrap();
    let worktree = base.join("session-checkout");
    run(
        &root,
        "git",
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            worktree.to_str().unwrap(),
        ],
    );
    std::fs::create_dir(worktree.join(".jj")).unwrap();
    let repo = crate::git::GitRepo::discover(&root).unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();
    let _installed = crate::phase_telemetry::install(recorder.clone());

    repo.worktree_remove_registered(&worktree, true).unwrap();

    assert!(!worktree.exists());
    assert_eq!(
        recorder.totals().1.get("jj_workspace_forget_failed"),
        Some(&1)
    );
}

/// A failed forget during a removal makes the lane due on the next worker
/// run, whatever its interval says.
#[test]
fn a_failed_removal_forget_makes_the_lane_due_at_once() {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(root.join(".jj")).unwrap();
    run(&root, "git", &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n/.jj/\n").unwrap();
    run(&root, "git", &["add", ".gitignore"]);
    run(&root, "git", &["commit", "-qm", "fixture"]);
    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(&root).unwrap();
    // The first pass runs (the listing of this bare `.jj` fails) and
    // schedules the next one an hour away.
    assert!(broker.run_jj_orphan_workspace_lane().is_some());
    assert!(broker.run_jj_orphan_workspace_lane().is_none());
    crate::vcs::record_forget_failure(&root, "a test checkout", "forget refused");
    assert!(broker.run_jj_orphan_workspace_lane().is_some());
    // The request is consumed by that pass.
    assert!(broker.run_jj_orphan_workspace_lane().is_none());
}

/// A workspace is registered without its files, which are written once the
/// workspace lock is free; a sparse canonical checkout keeps its patterns.
/// Here for this module's real-JJ helpers.
#[test]
fn a_new_workspace_gets_its_files_after_it_is_registered() {
    let bin = tempfile::tempdir().unwrap();
    if std::env::var_os("AETHYME_TEST_TWO_STEP_ADD_CHILD").is_none() {
        let Some(jj) = real_jj_or_skip() else { return };
        std::os::unix::fs::symlink(jj.canonicalize().unwrap(), bin.path().join("jj")).unwrap();
    }
    if !in_child_with_path(
        "a_new_workspace_gets_its_files_after_it_is_registered",
        bin.path(),
        "AETHYME_TEST_TWO_STEP_ADD_CHILD",
    ) {
        return;
    }
    let owner = tempfile::tempdir().unwrap();
    let base = owner.path().canonicalize().unwrap();
    let root = base.join("repository");
    std::fs::create_dir_all(root.join("dir")).unwrap();
    run(&root, "git", &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n").unwrap();
    std::fs::write(root.join("base.txt"), "base\n").unwrap();
    std::fs::write(root.join("dir/deep.txt"), "deep\n").unwrap();
    run(&root, "git", &["add", ".gitignore", "base.txt", "dir"]);
    run(&root, "git", &["commit", "-qm", "fixture"]);
    run(&root, "jj", &["git", "init", "--colocate"]);
    let head = run(&root, "git", &["rev-parse", "HEAD"]).trim().to_string();

    let id = "commit_id ++ ' ' ++ change_id";
    let of = |dir: &Path, revision: &str| {
        run(
            dir,
            "jj",
            &[
                "--ignore-working-copy",
                "log",
                "-r",
                revision,
                "--no-graph",
                "-T",
                id,
            ],
        )
    };
    // Through the backend, as a start does it.
    let whole = base.join("whole");
    let backend = crate::vcs::VcsBackend::JjColocated;
    backend
        .add_workspace(&root, "whole", &whole, &head)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(whole.join("dir/deep.txt")).unwrap(),
        "deep\n"
    );
    assert_eq!(run(&whole, "git", &["status", "--porcelain"]), "");
    assert_eq!(run(&whole, "git", &["rev-parse", "HEAD"]).trim(), head);
    assert_eq!(run(&whole, "jj", &["sparse", "list"]).trim(), ".");
    assert!(of(&whole, "@-").starts_with(&head));
    // Colocated, registered once under its own path, and stable: a later
    // snapshotting command keeps the change id a start records.
    let colocated = run(&whole, "jj", &["git", "colocation", "status"]);
    assert!(colocated.contains("currently colocated"), "{colocated}");
    let change = of(&whole, "@");
    run(&whole, "jj", &["status"]);
    assert_eq!(of(&whole, "@"), change);
    let listed = run(&root, "git", &["worktree", "list", "--porcelain"]);
    assert!(listed.contains(&format!("worktree {}\n", whole.display())));
    assert_eq!(listed.matches("worktree ").count(), 2, "{listed}");
    assert!(!whole.join(".jj/aethyme-link").exists());
    assert_eq!(run(&root, "git", &["worktree", "prune", "-v", "-n"]), "");
    let names = workspace_names(&root);
    assert!(names.contains(&"whole".to_string()), "{names:?}");

    // Relative worktree links, on a base JJ has never imported.
    run(
        &root,
        "git",
        &["config", "worktree.useRelativePaths", "true"],
    );
    let tree = format!("{head}^{{tree}}");
    let unseen = run(
        &root,
        "git",
        &["commit-tree", &tree, "-p", &head, "-m", "unseen"],
    );
    let relative = base.join("relative");
    backend
        .add_workspace(&root, "relative", &relative, unseen.trim())
        .unwrap();
    assert!(of(&relative, "@-").starts_with(unseen.trim()));
    assert_eq!(run(&relative, "git", &["status", "--porcelain"]), "");
    assert_eq!(run(&root, "git", &["worktree", "prune", "-v", "-n"]), "");

    // A base that does not exist: nothing stays registered.
    let failed = base.join("failed");
    std::fs::create_dir(&failed).unwrap();
    backend
        .add_workspace(&root, "failed", &failed, &"1".repeat(40))
        .unwrap_err();
    assert!(!failed.join(".jj").exists() && !failed.join(".git").exists());
    assert!(!workspace_names(&root).contains(&"failed".to_string()));

    // A registrar JJ no longer works in is replaced, and the add goes on.
    let registrar = crate::jj_registrar::directory(&root);
    assert_ne!(registrar, root);
    std::fs::write(registrar.join(".jj/repo"), "/nowhere").unwrap();
    let after = base.join("after");
    backend
        .add_workspace(&root, "after", &after, &head)
        .unwrap();
    assert!(after.join("base.txt").exists() && !registrar.join(".jj").exists());

    // Forgetting works from a new registrar and leaves the others.
    let again = base.join("again");
    backend
        .add_workspace(&root, "again", &again, &head)
        .unwrap();
    assert!(registrar.join(".jj").exists());
    backend.forget_workspace(&root, "again").unwrap();
    let names = workspace_names(&root);
    assert!(!names.contains(&"again".to_string()) && names.contains(&"after".to_string()));

    run(&root, "jj", &["sparse", "set", "--clear", "--add", "dir"]);
    let sparse = base.join("sparse");
    backend
        .add_workspace(&root, "sparse", &sparse, &head)
        .unwrap();
    assert!(sparse.join("dir/deep.txt").exists() && !sparse.join("base.txt").exists());
}
