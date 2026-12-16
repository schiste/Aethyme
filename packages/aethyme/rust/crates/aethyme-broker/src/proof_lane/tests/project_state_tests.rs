use super::project_fixtures::{Fixture, write};
use super::{NOON_MS, row};
use crate::proof_lane::ProjectLane;
use crate::proof_lane::decisions::parse_open;
use crate::proof_lane::ledger::ProofOutcome;
use crate::proof_lane::project_lock::try_lock;
use crate::proof_lane::project_state::{ProjectState, derive, report_outcome};

const FLIGHT: ProjectLane = ProjectLane::Flight;

fn state_of(fixture: &Fixture) -> ProjectState {
    derive(&fixture.workdir(FLIGHT), FLIGHT, false, None).state
}

#[test]
fn a_directory_with_no_state_is_new() {
    let fixture = Fixture::new();
    assert_eq!(state_of(&fixture), ProjectState::New);
    std::fs::create_dir_all(fixture.workdir(FLIGHT)).unwrap();
    assert_eq!(state_of(&fixture), ProjectState::New);
}

#[test]
fn a_held_lock_is_running_whatever_the_files_say() {
    let fixture = Fixture::new();
    let state = fixture.state(FLIGHT);
    write(&state.join("DECISIONS.md"), "## D1 [open] q\n");
    let held = try_lock(&fixture.root, FLIGHT, "parser").unwrap().unwrap();
    assert!(crate::proof_lane::project_lock::is_held(
        &fixture.root,
        FLIGHT,
        "parser"
    ));
    assert_eq!(
        derive(&fixture.workdir(FLIGHT), FLIGHT, true, None).state,
        ProjectState::Running
    );
    drop(held);
    assert!(!crate::proof_lane::project_lock::is_held(
        &fixture.root,
        FLIGHT,
        "parser"
    ));
}

#[test]
fn an_open_decision_is_awaiting_a_decision_and_lists_the_questions() {
    let fixture = Fixture::new();
    let state = fixture.state(FLIGHT);
    write(
        &state.join("DECISIONS.md"),
        "# DECISIONS\n\n<!--\n## D1 [open] The template example\n-->\n\
         ## D1 [ruled] Answered question\n## D2 [open] May lookup be empty?\n- **Blocks:** x\n",
    );
    let reading = derive(&fixture.workdir(FLIGHT), FLIGHT, false, None);
    assert_eq!(reading.state, ProjectState::AwaitingDecision);
    assert_eq!(reading.open_decisions.len(), 1);
    assert_eq!(reading.open_decisions[0].id, "D2");
    assert_eq!(reading.open_decisions[0].question, "May lookup be empty?");
    // Once the human rules, nothing is open.
    write(
        &state.join("DECISIONS.md"),
        "## D2 [ruled] May lookup be empty?\n",
    );
    assert_eq!(state_of(&fixture), ProjectState::Idle);
}

#[test]
fn any_state_file_or_earlier_session_is_idle() {
    let fixture = Fixture::new();
    write(&fixture.state(FLIGHT).join("NOTES.md"), "notes\n");
    assert_eq!(state_of(&fixture), ProjectState::Idle);
    let empty = Fixture::new();
    let last = row("flight:parser", "d", ProofOutcome::Unknown, NOON_MS);
    assert_eq!(
        derive(&empty.workdir(FLIGHT), FLIGHT, false, Some(&last)).state,
        ProjectState::Idle
    );
}

#[test]
fn the_skills_report_heading_is_reported() {
    let fixture = Fixture::new();
    let state = fixture.state(FLIGHT);
    write(
        &state.join("REPORT.md"),
        "\n# parser — flight lane: no bug found in the translation (semantics abc)\n\nbody\n",
    );
    assert_eq!(state_of(&fixture), ProjectState::Reported);
    assert_eq!(
        report_outcome(&fixture.workdir(FLIGHT), FLIGHT).as_deref(),
        Some("no bug found in the translation (semantics abc)")
    );
    // Not the marker: wrong lane, no outcome, no title, not the first heading.
    for text in [
        "# parser — cert lane: inconclusive\n",
        "# parser — flight lane:\n",
        "#  — flight lane: inconclusive\n",
        "Notes\n# parser — flight lane: inconclusive\n",
        "parser — flight lane: inconclusive\n",
    ] {
        write(&state.join("REPORT.md"), text);
        assert_eq!(
            report_outcome(&fixture.workdir(FLIGHT), FLIGHT),
            None,
            "{text:?}"
        );
    }
    write(
        &state.join("REPORT.md"),
        "# parser — flight lane: inconclusive\n",
    );
    write(&state.join("DECISIONS.md"), "## D1 [open] still asking\n");
    assert_eq!(state_of(&fixture), ProjectState::AwaitingDecision);
}

#[test]
fn a_last_session_that_could_not_start_is_unavailable() {
    let fixture = Fixture::new();
    let last = row(
        "flight:parser",
        "d",
        ProofOutcome::AdapterUnavailable,
        NOON_MS,
    );
    let reading = derive(&fixture.workdir(FLIGHT), FLIGHT, false, Some(&last));
    assert_eq!(reading.state, ProjectState::Unavailable);
    write(
        &fixture.state(FLIGHT).join("DECISIONS.md"),
        "## D1 [open] q\n",
    );
    assert_eq!(
        derive(&fixture.workdir(FLIGHT), FLIGHT, false, Some(&last)).state,
        ProjectState::AwaitingDecision
    );
}

#[test]
fn decisions_follow_the_skills_heading_syntax() {
    let text = "## D1 [open] first\n##D2 [open] no space\n## D3[open] no space\n## D [open] no number\n\
                ## D4 [OPEN] case\n## D5 [open]\n  ## D6 [open] indented\n###  D7 [open] deeper\n\
                ## D8   [open]    spaced   \n<!-- ## D9 [open] hidden -->\n## D10 [open] after\n\
                <!-- unterminated\n## D11 [open] visible\n";
    let found: Vec<(String, String)> = parse_open(text)
        .into_iter()
        .map(|decision| (decision.id, decision.question))
        .collect();
    assert_eq!(
        found,
        [
            ("D1".into(), "first".into()),
            ("D5".into(), String::new()),
            ("D8".into(), "spaced".into()),
            ("D10".into(), "after".into()),
            ("D11".into(), "visible".into()),
        ]
    );
}
