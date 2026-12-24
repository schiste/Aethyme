//! The public surface of the experimental knowledge schema: graph audit,
//! domain identity and terminology, and authored resources.

use std::collections::{BTreeMap, BTreeSet};

use aethyme_graph_schema::knowledge::domains::{
    Error, Lookup, Terms, allocate, lookup, merge_created, valid_id,
};
use aethyme_graph_schema::knowledge::profiles::{
    Actor, Applicability, Authority, Coverage, Edition, Editorial, Evidence, Implementation,
    Lifecycle, Profile, Provenance, Resource, Verification,
};
use aethyme_graph_schema::knowledge::{
    Edge, Graph, Kind, Layer, Node, ProfileRef, Relation, SourceRange, VERSION, Visibility,
};

fn node(id: &str, kind: Kind) -> Node {
    Node {
        id: id.into(),
        kind,
        layer: Layer::Intent,
        home: None,
        source: None,
        partial: false,
        profile: None,
    }
}

fn edge(from: &str, to: &str, relation: Relation) -> Edge {
    Edge {
        from: from.into(),
        to: to.into(),
        relation,
        qualifier: None,
    }
}

fn audit(nodes: Vec<Node>, edges: Vec<Edge>) -> (usize, usize, Vec<Relation>) {
    let graph = Graph {
        schema_version: VERSION,
        nodes,
        edges,
    };
    let audit = graph.audit();
    (
        audit.invalid,
        audit.dangling,
        audit.cyclic.into_iter().collect(),
    )
}

#[test]
fn audit_counts_each_invalid_node() {
    let source = |path: &str, revision: &str, start_line, end_line| {
        let mut n = node("n", Kind::Symbol);
        n.source = Some(SourceRange {
            path: path.into(),
            revision: revision.into(),
            start_line,
            end_line,
        });
        n
    };
    let profile = |id: &str, revision: &str| {
        let mut n = node("n", Kind::Symbol);
        n.profile = Some(ProfileRef {
            id: id.into(),
            revision: revision.into(),
        });
        n
    };
    assert_eq!(audit(vec![source("p", "r", 1, 1),], vec![]).0, 0);
    assert_eq!(audit(vec![profile("p", "r")], vec![]).0, 0);
    for bad in [
        node(" ", Kind::Symbol),
        source("", "r", 1, 1),
        source("p", "", 1, 1),
        source("p", "r", 0, 1),
        source("p", "r", 2, 1),
        profile("", "r"),
        profile("p", ""),
    ] {
        assert_eq!(audit(vec![bad.clone()], vec![]).0, 1, "{bad:?}");
    }
    let twice = vec![node("n", Kind::Symbol), node("n", Kind::Test)];
    assert_eq!(audit(twice, vec![]).0, 1);
}

#[test]
fn audit_requires_a_domain_home_and_one_parent() {
    let mut child = node("child", Kind::Symbol);
    child.home = Some("home".into());
    let with_home = |kind| audit(vec![child.clone(), node("home", kind)], vec![]).1;
    assert_eq!(with_home(Kind::Domain), 0);
    assert_eq!(with_home(Kind::Concept), 1);

    let nodes = || ["a", "b", "c"].map(|id| node(id, Kind::Concept)).to_vec();
    let contains = |from, to| edge(from, to, Relation::Contains);
    // An acyclic chain is clean.
    let chain = vec![contains("a", "b"), contains("b", "c")];
    assert_eq!(audit(nodes(), chain), (0, 0, vec![]));
    let two_parents = vec![contains("a", "c"), contains("b", "c")];
    assert_eq!(audit(nodes(), two_parents).0, 1);
    let duplicate = vec![
        edge("a", "b", Relation::Related),
        edge("a", "b", Relation::Related),
    ];
    assert_eq!(audit(nodes(), duplicate).0, 1);
    let cycle = vec![contains("a", "b"), contains("b", "a")];
    assert_eq!(audit(nodes(), cycle).2, vec![Relation::Contains]);

    let err = Graph::rebuild(nodes(), vec![contains("a", "missing")]).unwrap_err();
    assert_eq!(err.action, Some("repair_sources_and_rebuild"));
    assert_eq!(err.dangling, 1);
}

#[test]
fn every_kind_has_its_own_id_prefix() {
    let kinds = [
        (Kind::Domain, "domain"),
        (Kind::Concept, "concept"),
        (Kind::Capability, "capability"),
        (Kind::Requirement, "requirement"),
        (Kind::Decision, "decision"),
        (Kind::Component, "component"),
        (Kind::Document, "document"),
        (Kind::Section, "section"),
        (Kind::Symbol, "symbol"),
        (Kind::Test, "test"),
        (Kind::Configuration, "configuration"),
        (Kind::Event, "event"),
        (Kind::Evidence, "evidence"),
    ];
    let mut used = BTreeSet::new();
    for (kind, name) in kinds {
        let (id, retries) = allocate(kind, "a-slug", &mut used, || Some([1; 10])).unwrap();
        assert_eq!(id, format!("{name}_a-slug_1111111111"));
        assert_eq!(retries, 0);
        assert!(valid_id(kind, &id));
    }
}

#[test]
fn id_allocation_and_merge_fail_closed() {
    let kind = Kind::Concept;
    assert!(!valid_id(kind, "no-separator"));
    assert!(!valid_id(kind, "concept_0000000000"));
    let mut used = BTreeSet::new();
    assert_eq!(
        allocate(kind, "Bad Slug", &mut used, || Some([0; 10])),
        Err(Error::Invalid)
    );
    assert_eq!(
        allocate(kind, "ok", &mut used, || None),
        Err(Error::Entropy)
    );

    let good = "concept_ok_0000000000".to_string();
    let bad = [(kind, good.clone()), (kind, "concept_bad".into())];
    assert_eq!(merge_created(&mut used, bad), Err(Error::Invalid));
    assert!(used.is_empty());
    assert_eq!(merge_created(&mut used, [(kind, good.clone())]), Ok(()));
    assert_eq!(used, BTreeSet::from([good]));
}

#[test]
fn lookup_skips_unknown_ids_and_rename_rejects_blanks() {
    let mut terms = Terms::default();
    assert_eq!(terms.rename(" ".into(), "x".into()), Err(Error::Invalid));
    assert_eq!(terms.rename("en".into(), " ".into()), Err(Error::Invalid));
    assert_eq!(terms, Terms::default());
    terms.external.insert("Ext".into());

    let catalog = BTreeMap::from([("known".to_string(), terms)]);
    let scope = BTreeSet::from(["absent".to_string(), "known".to_string()]);
    assert_eq!(
        lookup(&catalog, &scope, "en", "Ext"),
        Lookup::Unique("known".into())
    );
}

fn resource() -> Resource {
    Resource {
        id: "requirement_a_0000000000".into(),
        revision: "r1".into(),
        lifecycle: Lifecycle {
            editorial: Editorial::Approved,
            applicability: Applicability::Current,
            implementation: Implementation::Partial,
            authority: Authority::Normative,
            visibility: Visibility::Internal,
        },
        provenance: Provenance {
            source: "s".into(),
            source_revision: "abc".into(),
            actor: Actor::Agent,
            rationale: "why".into(),
            rejected_alternatives: vec![],
        },
        editions: vec![Edition {
            language: "en".into(),
            edition: "1".into(),
            title: "t".into(),
            body: "b".into(),
        }],
        profiles: vec![],
        evidence: vec![],
    }
}

fn receipt(resource_revision: &str, visibility: Visibility) -> Evidence {
    Evidence {
        evidence_id: "e".into(),
        resource_revision: resource_revision.into(),
        implementation_revision: "impl".into(),
        passed: true,
        visibility,
    }
}

#[test]
fn verification_needs_a_current_pass_on_delivered_work() {
    let mut r = resource();
    r.evidence = vec![receipt("old", Visibility::Public); 2];
    assert_eq!(r.verification("impl"), Verification::Stale);
    r.evidence.push(receipt("r1", Visibility::Public));
    assert_eq!(r.verification("impl"), Verification::Verified);
    r.lifecycle.implementation = Implementation::Unimplemented;
    assert_eq!(r.verification("impl"), Verification::Stale);
}

#[test]
fn every_profile_must_carry_a_value() {
    let variants: [fn(String) -> Profile; 18] = [
        Profile::Vision,
        Profile::Principle,
        Profile::Strategy,
        Profile::Goal,
        Profile::Metric,
        Profile::Persona,
        Profile::UserProblem,
        Profile::Research,
        Profile::Feature,
        Profile::AcceptanceScenario,
        Profile::Contract,
        Profile::Decision,
        Profile::Proposal,
        Profile::Milestone,
        Profile::Task,
        Profile::Lesson,
        Profile::Incident,
        Profile::Evaluation,
    ];
    for variant in variants {
        let mut r = resource();
        r.profiles = vec![variant("value".into())];
        assert_eq!(r.validate(), Ok(()));
        r.profiles = vec![variant(" ".into())];
        assert_eq!(r.validate(), Err("missing required data"));
    }
}

#[test]
fn validation_names_each_contradiction_and_coverage_counts_it() {
    let mut blank = resource();
    blank.provenance.source = " ".into();
    assert_eq!(blank.validate(), Err("missing required data"));

    let mut unapproved = resource();
    unapproved.lifecycle.editorial = Editorial::Draft;
    assert_eq!(
        unapproved.validate(),
        Err("normative intent requires approval")
    );

    let mut leaking = resource();
    leaking.evidence = vec![receipt("r1", Visibility::Private)];
    assert_eq!(
        leaking.validate(),
        Err("restricted evidence would leak through a wider record")
    );

    let coverage = Coverage::inspect([&resource(), &blank, &unapproved, &leaking]);
    assert_eq!(coverage.resources, 4);
    assert_eq!(coverage.with_source, 3);
    assert_eq!(coverage.missing_required, 1);
    assert_eq!(coverage.contradictions, 2);
}
