use super::inventory::complete;
use super::*;

pub(in crate::initiative) fn spike() -> Initiative {
    Initiative {
        owner_session: 7,
        revision: 1,
        objective: "spike".into(),
        scope: vec!["migration".into()],
        milestones: vec![],
        status: Status::Active,
        visibility: Visibility::Internal,
        retention: Retention::Transient,
        artifacts: vec![],
        closure: None,
    }
}

#[test]
fn negative_is_not_a_decision() {
    let old = spike();
    let abandon = |item: &Initiative, rationale: Option<String>| {
        complete(item, 1, true, "head".into(), rationale)
    };
    assert!(abandon(&old, None).is_err());
    assert!(abandon(&old, Some("see scratch://logs".into())).is_err());
    let why = Some("Throughput regressed".into());
    let closed = abandon(&old, why.clone()).unwrap();
    assert!(closed.closure.as_ref().unwrap().findings.is_empty());
    assert_eq!(abandon(&closed, why).unwrap(), closed);
}

#[test]
fn existing_decision_and_benchmark_survive() {
    let mut item = spike();
    item.status = Status::Closing;
    item.closure = Some(Closure {
        queue_id: Some(1),
        head: "head".into(),
        candidate: Some("merge".into()),
        findings: BTreeMap::from([(
            "migration".into(),
            Finding {
                revision: "r2".into(),
                source: "benchmark".into(),
                source_revision: "r1".into(),
                categories: vec!["benchmark".into(), "decision".into(), "lesson".into()],
                consolidated: true,
            },
        )]),
        rationale: None,
    });
    assert!(complete(&item, 1, false, "moved".into(), None).is_err());
    assert!(complete(&item, 1, false, "head".into(), Some("none".into())).is_err());
    let done = complete(&item, 1, false, "head".into(), None).unwrap();
    assert_eq!(done.closure, item.closure);
    assert_eq!(done.status, Status::Distilled);
}
