use super::super::close::tests::spike;
use super::*;

fn fixture(roots: &Roots) -> Snapshot<'_> {
    let mut item = spike();
    item.status = Status::Distilled;
    item.closure = Some(Closure {
        queue_id: None,
        head: "head".into(),
        candidate: None,
        findings: BTreeMap::new(),
        rationale: Some("inconclusive".into()),
    });
    for (id, size) in [("a", 2), ("b", 3), ("a", 2)] {
        item.artifacts.push(Artifact {
            kind: MediaKind::Recording,
            visibility: item.visibility,
            retention: item.retention,
            summary: "demo".into(),
            sha256: id.into(),
            bytes: size,
        });
    }
    Snapshot {
        gc_digest: "gc",
        roots,
        records: BTreeMap::from([(
            7,
            Record {
                item,
                cleaned_at: Some(10),
            },
        )]),
    }
}

#[test]
fn interrupted_journal_recovers_and_rechecks() {
    let mut roots = Roots {
        complete: true,
        generation: "g1".into(),
        ..Default::default()
    };
    let snapshot = fixture(&roots);
    assert_eq!(snapshot.plan(7, 10, 5).unwrap().phase, Status::Archived);
    assert_eq!(snapshot.plan(7, 14, 5).unwrap().phase, Status::Grace);
    let plan = snapshot.plan(7, 15, 5).unwrap();
    let mut journal = Rehearsal::default();
    journal.apply(&plan, &plan, 1).unwrap();
    assert_eq!(journal.simulated_bytes, 2);
    let bytes = serde_json::to_vec(&journal).unwrap();
    let mut resumed: Rehearsal = serde_json::from_slice(&bytes).unwrap();
    roots.generation = "g2".into();
    assert!(
        resumed
            .apply(&plan, &fixture(&roots).plan(7, 16, 5).unwrap(), 1)
            .is_err()
    );
    resumed.apply(&plan, &plan, 1).unwrap();
    resumed.apply(&plan, &plan, 1).unwrap();
    assert_eq!(resumed.simulated_bytes, plan.pressure.eligible_bytes);
    assert_eq!(resumed.simulated_bytes, 5);
    assert_eq!(resumed.phase, Some(Status::Reclaimed));
}

#[test]
fn unknown_shared_and_protected_fail_closed() {
    let mut roots = Roots::default();
    assert!(fixture(&roots).plan(7, 20, 1).is_err());
    roots.complete = true;
    roots.generation = "g".into();
    roots.missing_worktrees.insert(8);
    assert!(fixture(&roots).plan(7, 20, 1).is_err());
    roots.missing_worktrees.clear();
    roots.pins.insert("a".into());
    roots.drafts.insert("b".into());
    assert_eq!(fixture(&roots).plan(7, 20, 1).unwrap().pressure.blocked, 2);
    roots.pins.clear();
    roots.drafts.clear();
    roots.collection_references.insert("a".into());
    roots.exceptions.insert("b".into(), "audit".into());
    assert_eq!(fixture(&roots).plan(7, 20, 1).unwrap().pressure.blocked, 2);
    roots.collection_references.clear();
    roots.exceptions.clear();
    let mut snapshot = fixture(&roots);
    let mut other = spike();
    other.owner_session = 8;
    other
        .artifacts
        .push(snapshot.records[&7].item.artifacts[0].clone());
    snapshot.records.insert(
        8,
        Record {
            item: other,
            cleaned_at: None,
        },
    );
    snapshot.records.get_mut(&7).unwrap().item.artifacts[1].retention = Retention::Protected;
    assert_eq!(snapshot.plan(7, 20, 1).unwrap().pressure.blocked, 2);
}
