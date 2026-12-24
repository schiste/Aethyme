use super::*;
use aethyme_graph_schema::knowledge::{
    Visibility,
    profiles::{Actor, Applicability, Edition, Evidence, Provenance},
};

const HOME: &str = "domain_a_0123456789";
const ID: &str = "requirement_export_0123456789";

fn fixture() -> (Snapshot, Context) {
    let mut snapshot = Snapshot::default();
    snapshot.entries.insert(
        HOME.into(),
        Entry {
            node: Node {
                id: HOME.into(),
                kind: Kind::Domain,
                layer: Layer::Intent,
                home: None,
                source: None,
                partial: false,
                profile: None,
            },
            resource: None,
            terms: None,
            governance: Some(Domain {
                parent: None,
                policy: domains::Policy {
                    visibility: Visibility::Internal,
                    denied: BTreeSet::new(),
                },
            }),
            links: BTreeSet::new(),
        },
    );
    let resource = Resource {
        id: ID.into(),
        revision: "one".into(),
        profiles: vec![],
        lifecycle: Lifecycle {
            visibility: Visibility::Internal,
            editorial: Editorial::Draft,
            authority: Authority::Advisory,
            implementation: Implementation::Unimplemented,
            applicability: Applicability::Current,
        },
        provenance: Provenance {
            source: "spec.md".into(),
            source_revision: "abc".into(),
            actor: Actor::Human,
            rationale: "Preserve labels".into(),
            rejected_alternatives: vec![],
        },
        evidence: vec![],
        editions: vec![Edition {
            language: "en".into(),
            edition: "1".into(),
            title: "Export".into(),
            body: "CSV".into(),
        }],
    };
    snapshot.entries.insert(
        ID.into(),
        Entry {
            node: Node {
                id: ID.into(),
                kind: Kind::Requirement,
                home: Some(HOME.into()),
                source: None,
                layer: Layer::Intent,
                partial: false,
                profile: Some(ProfileRef {
                    id: ID.into(),
                    revision: resource.revision.clone(),
                }),
            },
            governance: None,
            terms: None,
            resource: Some(resource),
            links: BTreeSet::new(),
        },
    );
    (
        snapshot,
        Context {
            subject: "tree".into(),
            now_ms: 100,
            human_authorities: BTreeSet::from(["owner".into()]),
            ..Default::default()
        },
    )
}

#[test]
fn evidence_and_approval_are_independent_and_subject_bound() {
    let (base, mut ctx) = fixture();
    let mut next = base.clone();
    let record = next.entries.get_mut(ID).unwrap().resource.as_mut().unwrap();
    record.lifecycle.editorial = Editorial::Approved;
    record.lifecycle.implementation = Implementation::Shipped;
    assert!(!evaluate(&base, &next, &ctx).passes());
    ctx.approvals
        .insert(("tree".into(), ID.into(), "owner".into()));
    assert!(!evaluate(&base, &next, &ctx).passes());
    next.entries
        .get_mut(ID)
        .unwrap()
        .resource
        .as_mut()
        .unwrap()
        .evidence
        .push(Evidence {
            evidence_id: "check".into(),
            resource_revision: "one".into(),
            implementation_revision: "impl".into(),
            passed: true,
            visibility: Visibility::Internal,
        });
    assert!(!evaluate(&base, &next, &ctx).passes());
    ctx.verified
        .insert(("tree".into(), ID.into(), "check".into(), "impl".into()));
    assert!(evaluate(&base, &next, &ctx).passes());
    ctx.subject = "rebased".into();
    assert!(!evaluate(&base, &next, &ctx).passes());
}

#[test]
fn empty_scope_unknowns_and_expiring_exceptions() {
    let (base, mut ctx) = fixture();
    assert!(!evaluate(&base, &Snapshot::default(), &ctx).passes());
    let mut next = base.clone();
    next.entries
        .get_mut(HOME)
        .unwrap()
        .governance
        .as_mut()
        .unwrap()
        .policy
        .visibility = Visibility::Public;
    assert!(!evaluate(&base, &next, &ctx).passes());
    ctx.exceptions.push(Exception {
        rule: Rule::Policy,
        target: HOME.into(),
        subject: "tree".into(),
        reviewer: "owner".into(),
        reason: "publish approved spec".into(),
        expires_ms: 101,
    });
    assert!(evaluate(&base, &next, &ctx).passes());
    next.entries.get_mut(ID).unwrap().node.partial = true;
    assert!(!evaluate(&base, &next, &ctx).passes());
    next.entries.get_mut(ID).unwrap().node.partial = false;
    ctx.now_ms = 101;
    assert!(!evaluate(&base, &next, &ctx).passes());
}

#[test]
fn a_record_whose_domain_is_missing_has_no_effective_policy() {
    let (mut base, context) = fixture();
    base.entries.remove(HOME);
    let mut next = base.clone();
    next.entries.get_mut(ID).unwrap().node.partial = true;
    let mut report = Report::default();
    report.protect(&base, &next, &context);
    assert!(
        report
            .findings
            .iter()
            .any(|finding| finding.reason == "unresolved effective policy"),
        "{:?}",
        report.findings
    );
}
