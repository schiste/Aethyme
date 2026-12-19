use super::*;

fn requirement() -> Resource {
    Resource {
        id: "requirement_export_0123456789".into(),
        revision: "r1".into(),
        lifecycle: Lifecycle {
            editorial: Editorial::Approved,
            applicability: Applicability::Current,
            implementation: Implementation::Unimplemented,
            authority: Authority::Normative,
            visibility: Visibility::Public,
        },
        editions: vec![Edition {
            language: "en".into(),
            edition: "1".into(),
            title: "Export".into(),
            body: "Preserve Unicode.".into(),
        }],
        provenance: Provenance {
            source: "spec.md".into(),
            source_revision: "abc".into(),
            actor: Actor::Human,
            rationale: "Enable exchange.".into(),
            rejected_alternatives: vec![],
        },
        profiles: vec![],
        evidence: vec![],
    }
}

#[test]
fn authority_is_independent_of_delivery_and_checks() {
    let mut r = requirement();
    assert!(r.validate().is_ok());
    assert!(r.authoritative());
    assert_eq!(r.verification("a"), Verification::Unknown);
    r.lifecycle.implementation = Implementation::Shipped;
    r.evidence.push(Evidence {
        evidence_id: "check".into(),
        resource_revision: "r1".into(),
        implementation_revision: "a".into(),
        passed: true,
        visibility: Visibility::Public,
    });
    assert_eq!(r.verification("a"), Verification::Verified);
    assert_eq!(r.verification("b"), Verification::Stale);
    r.evidence[0].passed = false;
    assert_eq!(r.verification("a"), Verification::Failed);
    r.lifecycle.applicability = Applicability::Historical;
    assert!(!r.authoritative());
    assert_eq!(
        r,
        serde_json::from_slice::<Resource>(&serde_json::to_vec(&r).unwrap()).unwrap()
    );
}

#[test]
fn editions_share_identity_and_may_not_widen_scope() {
    let mut r = requirement();
    r.profiles
        .push(Profile::Strategy("Serve local users".into()));
    r.lifecycle.visibility = Visibility::Private;
    assert!(!r.visible(Visibility::Public, Visibility::Internal));
    let mut translated = r.editions[0].clone();
    translated.language = "fr".into();
    r.editions.push(translated.clone());
    assert!(r.validate().is_ok());
    translated.language = "FR".into();
    r.editions.push(translated);
    assert!(r.validate().is_err());
    let coverage = Coverage::inspect([&r, &requirement()]);
    assert_eq!(coverage.with_profile, 1);
    assert_eq!(coverage.contradictions, 1);
}

#[test]
fn historical_decision_keeps_reverse_link_to_successor() {
    use crate::knowledge::{Edge, Graph, Kind, Layer, Node, ProfileRef, Relation};
    let mut previous = requirement();
    previous.id = "decision_export_0123456789".into();
    previous.lifecycle.applicability = Applicability::Historical;
    previous
        .profiles
        .push(Profile::Decision("Keep original export.".into()));
    let mut next = previous.clone();
    next.id = "decision_export_012345678A".into();
    next.lifecycle.applicability = Applicability::Current;
    let node = |item: &Resource| Node {
        id: item.id.clone(),
        kind: Kind::Decision,
        layer: Layer::Intent,
        home: None,
        source: None,
        partial: false,
        profile: Some(ProfileRef {
            id: item.id.clone(),
            revision: item.revision.clone(),
        }),
    };
    let graph = Graph::rebuild(
        vec![node(&previous), node(&next)],
        vec![Edge {
            from: next.id.clone(),
            to: previous.id.clone(),
            relation: Relation::Supersedes,
            qualifier: None,
        }],
    )
    .unwrap();
    assert!(!previous.authoritative());
    assert!(next.authoritative());
    assert_eq!(
        graph
            .incoming(&previous.id, Relation::Supersedes)
            .next()
            .unwrap()
            .from,
        next.id
    );
}
