//! The flight lane asks the skill's memory guard whether a build can run
//! before it deletes, fetches or builds anything.

use std::path::Path;

use super::project_fixtures::{Fixture, write};
use crate::proof_lane::{ProjectAction, ProjectLane, repin_semantics, run_project};

/// A fixture whose skill ships a guard that refuses its probe, and whose
/// fetch would leave a marker; the default build is in force.
fn refusing_guard() -> Fixture {
    let mut fixture = Fixture::new();
    fixture.config.flight.semantics_build = None;
    fixture.config.flight.semantics_fetch = Some(vec!["touch".into(), "fetched-marker".into()]);
    let guard = fixture.skill.join("scripts/memguard.sh");
    write(
        &guard,
        "#!/bin/sh\n[ \"$1\" = --probe ] && { echo 'memguard: STOP: no systemd-run' >&2; exit 75; }\nexit 0\n",
    );
    write(
        &fixture
            .skill
            .join("semantics/.lake/packages/dep/Keep.olean"),
        "keep\n",
    );
    fixture
}

fn untouched(skill: &Path) {
    assert!(
        skill
            .join("semantics/.lake/packages/dep/Keep.olean")
            .is_file()
    );
    assert!(!skill.join("semantics/fetched-marker").exists());
}

#[test]
fn a_refused_probe_stops_a_flight_session_before_any_delete_or_fetch() {
    let fixture = refusing_guard();
    fixture.mode(ProjectLane::Flight, "plain");
    let report = run_project(
        &fixture.config,
        &fixture.request(ProjectLane::Flight, ProjectAction::Start),
    );
    assert_eq!(report.status, "semantics_unavailable");
    assert_eq!(
        report.error.as_deref(),
        Some("memguard: STOP: no systemd-run")
    );
    assert_eq!(fixture.invocations(ProjectLane::Flight), 0);
    untouched(&fixture.skill);
}

#[test]
fn a_refused_probe_stops_a_repin_before_any_delete_or_fetch() {
    let fixture = refusing_guard();
    let report = repin_semantics(&fixture.config, &fixture.root);
    assert_eq!(report.status, "semantics_unavailable");
    assert_eq!(
        report.error.as_deref(),
        Some("memguard: STOP: no systemd-run")
    );
    untouched(&fixture.skill);
}
