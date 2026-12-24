//! Prebuilds and shared redeploys, which no person is watching.

use std::time::Duration;

use super::super::prebuild::{OutcomeReporter, run_for_repository};
use super::super::spec::HostEnvironmentsFile;
use super::fixture::{BACKGROUND, Fixture, REQUIRED};

struct Silent;

impl OutcomeReporter for Silent {
    fn report(&mut self, _: &crate::OutcomeReportRequest) -> serde_json::Value {
        serde_json::json!({ "status": "reported" })
    }
}

#[test]
fn an_unapproved_prebuild_runs_nothing_and_says_so_once() {
    let fixture = Fixture::new(BACKGROUND);
    fixture.commit(".aethyme/config.toml", REQUIRED);
    let mut lifecycle = fixture.lifecycle();
    let host = HostEnvironmentsFile::default();
    let mut details = Vec::new();
    for _ in 0..2 {
        let reports = run_for_repository(
            &mut lifecycle,
            &fixture.repo,
            &host,
            false,
            None,
            &mut Silent,
        )
        .unwrap();
        assert_eq!(reports[0].result, "not_approved", "{:?}", reports[0].detail);
        details.push(reports[0].detail.is_some());
    }
    assert_eq!(details, [true, false]);
    assert_eq!(fixture.ran(), "");

    fixture.approve();
    run_for_repository(
        &mut lifecycle,
        &fixture.repo,
        &host,
        true,
        None,
        &mut Silent,
    )
    .unwrap();
    assert!(fixture.ran().contains("template"), "{}", fixture.ran());
}

#[test]
fn an_unapproved_redeploy_changes_nothing_and_says_so_once() {
    // No template: its input digest needs Git, which a shared export lacks.
    let declared: String = BACKGROUND
        .lines()
        .filter(|line| !line.starts_with("template"))
        .map(|line| format!("{line}\n"))
        .collect();
    let fixture = Fixture::new(&declared);
    fixture.commit(".aethyme/config.toml", REQUIRED);
    fixture.approve();
    let mut lifecycle = fixture.lifecycle();
    let host = HostEnvironmentsFile::default();
    let wait = Duration::from_secs(5);
    let serving = lifecycle
        .shared_up(&fixture.repo, "repo-test", "base", &host, wait)
        .unwrap();
    let changed = declared.replace("echo provision", "echo reprovision");
    fixture.commit(".aethyme/environments.toml", &changed);
    let before = fixture.ran();

    let refused = lifecycle
        .shared_redeploy(&fixture.repo, "repo-test", "base", &host, wait, true)
        .unwrap_err();
    assert_eq!(refused.code(), "environment_commands_not_approved");
    let first = lifecycle
        .sync_shared(&fixture.repo, "repo-test", &host)
        .unwrap();
    assert!(
        first.iter().any(|line| line.contains("skipped")),
        "{first:?}"
    );
    let second = lifecycle
        .sync_shared(&fixture.repo, "repo-test", &host)
        .unwrap();
    assert!(second.is_empty(), "{second:?}");
    assert_eq!(fixture.ran(), before);
    let record = lifecycle.store.resolve(&serving.env_id).unwrap();
    assert_eq!(
        record.snapshot.source.commit,
        serving.snapshot.source.commit
    );
    lifecycle.down(&serving.env_id, None).unwrap();
}
