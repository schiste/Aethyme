use super::*;

#[test]
fn insight_fold_uses_earliest_valid_session_event() {
    let mut events = [150, 90, 190]
        .into_iter()
        .map(|ts| crate::types::Event {
            id: ts,
            schema_version: 1,
            ts,
            kind: "merge.submitted".into(),
            session_id: Some(1),
            payload_json: None,
        })
        .collect();
    retain_session_events(&mut events, &[(1, 100)].into_iter().collect());
    let folded = insights::fold_events(&events);
    assert_eq!(folded.stages[&1][&insights::Stage::Submitted], 150);
}
