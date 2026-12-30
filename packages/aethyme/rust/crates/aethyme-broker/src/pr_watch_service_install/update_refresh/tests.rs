use super::*;
use crate::scheduled_service::launchd::{LabelState, Observation};
use std::os::unix::fs::PermissionsExt as _;

const UUID: &str = "12345678-1234-4123-8123-123456789abc";

struct Fixture {
    _temp: tempfile::TempDir,
    managed: PathBuf,
    plan: Plan,
}

/// A service installed on v1 of an installation that also holds v2.
fn installed() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (home, repository, managed) = (root.join("home"), root.join("repo"), root.join("managed"));
    for directory in [&home, &repository] {
        fs::create_dir(directory).unwrap();
    }
    for version in ["v1", "v2"] {
        let router = managed.join("versions").join(version).join("aethyme");
        fs::create_dir_all(router.parent().unwrap()).unwrap();
        fs::write(&router, version).unwrap();
        fs::set_permissions(&router, fs::Permissions::from_mode(0o700)).unwrap();
    }
    // SAFETY: geteuid takes no pointers and only observes this process uid.
    let uid = unsafe { libc::geteuid() };
    let python = root.join("python3");
    fs::copy(managed.join("versions/v1/aethyme"), &python).unwrap();
    let router = managed.join("versions/v1/aethyme");
    let plan = Plan::new(&repository, UUID, &home, &router, &python, 420, uid).unwrap();
    install(&plan, &plan.digest).unwrap();
    Fixture {
        _temp: temp,
        managed,
        plan,
    }
}

impl Fixture {
    /// Update to v2 with launchd first answering `state`, and `refusals`
    /// refused bootstraps. Returns kept bundles, outcomes and launchctl verbs.
    fn update(
        &self,
        state: LabelState,
        refusals: usize,
    ) -> (Vec<OsString>, Vec<Value>, Vec<String>) {
        let current = std::cell::Cell::new(state);
        let mut refusals = refusals;
        let mut calls = Vec::new();
        let (kept, outcomes) = refresh_for_update_with(
            &self.plan.home,
            &self.managed,
            &self.managed.join("versions/v2/aethyme"),
            Instant::now() + Duration::from_secs(60),
            &mut Scheduler {
                state: &mut |_, _| Ok(current.get()),
                run: &mut |args| {
                    calls.push(args[0].clone());
                    if args[0] == "bootstrap" && refusals > 0 {
                        refusals -= 1;
                        return Ok(Observation::Refused);
                    }
                    current.set(match args[0].as_str() {
                        "bootstrap" => LabelState::Loaded,
                        _ => LabelState::NotLoaded,
                    });
                    Ok(Observation::Success)
                },
            },
        );
        (kept, outcomes, calls)
    }

    fn broker(&self) -> PathBuf {
        load(&self.plan.home, UUID).unwrap().0.broker
    }
}

#[test]
fn a_loaded_service_moves_to_the_new_version_and_is_loaded_again() {
    let fixture = installed();
    let (kept, outcomes, calls) = fixture.update(LabelState::Loaded, 0);
    assert_eq!(calls, ["bootout", "bootstrap"]);
    assert_eq!(outcomes[0]["outcome"], "refreshed_and_reloaded");
    assert!(kept.is_empty());
    let (plan, _, _) = load(&fixture.plan.home, UUID).unwrap();
    assert_eq!(plan.broker, fixture.managed.join("versions/v2/aethyme"));
    assert_eq!(plan.interval_seconds, 420);
    assert!(
        fs::read_to_string(&plan.unit_path)
            .unwrap()
            .contains("versions/v2/aethyme")
    );
    // Nothing left to do for a second update to the same version.
    assert_eq!(fixture.update(LabelState::Loaded, 0).1, Vec::<Value>::new());
}

/// What an installation that missed earlier refreshes looks like: launchd
/// still runs the service, and the version it names was removed long ago.
#[test]
fn a_service_whose_version_is_already_gone_is_repaired() {
    let fixture = installed();
    fs::remove_dir_all(fixture.managed.join("versions/v1")).unwrap();
    let (kept, outcomes, calls) = fixture.update(LabelState::Loaded, 0);
    assert_eq!(calls, ["bootout", "bootstrap"]);
    assert_eq!(outcomes[0]["outcome"], "refreshed_and_reloaded");
    assert!(kept.is_empty());
    assert!(fixture.broker().ends_with("v2/aethyme"));
}

#[test]
fn a_stopped_service_is_rebound_but_not_started() {
    let fixture = installed();
    let (_, outcomes, calls) = fixture.update(LabelState::NotLoaded, 0);
    assert!(calls.is_empty());
    assert_eq!(outcomes[0]["outcome"], "refreshed_not_loaded");
    assert!(fixture.broker().ends_with("v2/aethyme"));
}

#[test]
fn an_unknown_scheduler_state_changes_nothing_and_keeps_the_old_version() {
    let fixture = installed();
    let (kept, outcomes, calls) = fixture.update(LabelState::Unknown, 0);
    assert!(calls.is_empty());
    assert_eq!(outcomes[0]["outcome"], "refresh_failed");
    assert_eq!(kept, ["v1"]);
    assert!(fixture.broker().ends_with("v1/aethyme"));
}

#[test]
fn a_bootstrap_refused_while_launchd_lets_go_is_tried_again() {
    let fixture = installed();
    let (_, outcomes, calls) = fixture.update(LabelState::Loaded, 1);
    assert_eq!(calls, ["bootout", "bootstrap", "bootstrap"]);
    assert_eq!(outcomes[0]["outcome"], "refreshed_and_reloaded");
}

#[test]
fn a_service_that_never_loads_again_names_the_command_that_starts_it() {
    let fixture = installed();
    let (_, outcomes, _) = fixture.update(LabelState::Loaded, usize::MAX);
    assert_eq!(outcomes[0]["outcome"], "refreshed_bootstrap_unconfirmed");
    let digest = load(&fixture.plan.home, UUID).unwrap().0.digest;
    let next = outcomes[0]["next_action"].as_str().unwrap();
    assert!(next.ends_with(&format!("--confirm {digest}")), "{next}");
}

#[test]
fn a_failed_replacement_puts_the_old_files_back() {
    let fixture = installed();
    let before = load(&fixture.plan.home, UUID).unwrap().1;
    let files = [
        (fixture.plan.directory.join("plan.json"), b"new".to_vec()),
        (fixture.plan.home.join("absent/unit"), b"new".to_vec()),
    ];
    let directory = &fixture.plan.directory;
    assert!(super::super::replace::replace_files(&files, directory, fixture.plan.uid).is_err());
    assert_eq!(load(&fixture.plan.home, UUID).unwrap().1, before);
}

#[test]
fn another_installation_is_left_alone() {
    let fixture = installed();
    let other = tempfile::tempdir().unwrap();
    let (kept, outcomes) = refresh_for_update_with(
        &fixture.plan.home,
        other.path(),
        &fixture.managed.join("versions/v2/aethyme"),
        Instant::now() + Duration::from_secs(60),
        &mut Scheduler {
            state: &mut |_, _| panic!("launchd must not be asked"),
            run: &mut |_| panic!("launchd must not be told"),
        },
    );
    assert!(kept.is_empty() && outcomes.is_empty());
}
