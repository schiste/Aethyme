use super::*;
mod pipeline;
mod units;
use aethyme_graph_schema::knowledge::{
    Kind, Layer, Node, Visibility,
    domains::{Domain, Policy},
    profiles::*,
};

fn catalog() -> Catalog {
    let mut c = Catalog::default();
    for (path, text) in [
        (
            "registry.md",
            "| ID | Feature | Status |\n|---|---|---|\n| BOX-001 | Pack | missing |",
        ),
        ("help.md", "# How to\nBOX-001 supported"),
        ("archive/help.md", "# Old\nBOX-001 supported"),
    ] {
        for item in aethyme_producers::native::discover(path, text) {
            c.facts.push(Fact {
                state: if item.historical {
                    "archived"
                } else {
                    "unknown"
                },
                item,
                revision: "abc".into(),
                language: "en".into(),
                origin: "native",
                aliases: BTreeSet::new(),
                authoritative: false,
            });
        }
    }
    c
}

#[test]
fn advisory_and_historical_exclusion() {
    let c = catalog();
    let report = drift::assess(&c, "*", 10);
    assert_eq!(report["historical_excluded"], 1);
    assert!(report.to_string().contains("check_help_matrix"));
    assert!(report.to_string().contains("missing_implementation"));
    assert_eq!(drift::assess(&c, "unrelated", 1)["findings"], json!([]));
    let r = rank::search(&c, "BOX-001", "why", 1);
    assert_eq!(r["citations"].as_array().unwrap().len(), 1);
    assert_eq!(r["trust_policy"]["safe_to_use_as_answer"], false);
    assert!(r["omitted"].as_u64().unwrap() > 0);
}

#[test]
fn visibility_precedes_ranking() {
    let mut snapshot = Snapshot::default();
    let mut entry = store::Entry {
        node: Node {
            id: "home".into(),
            kind: Kind::Domain,
            layer: Layer::Intent,
            home: None,
            source: None,
            partial: false,
            profile: None,
        },
        governance: Some(Domain {
            parent: None,
            policy: Policy {
                visibility: Visibility::Restricted,
                denied: BTreeSet::new(),
            },
        }),
        resource: None,
        terms: None,
        links: BTreeSet::new(),
    };
    snapshot.entries.insert("home".into(), entry.clone());
    entry.governance = None;
    entry.node.id = "x".into();
    entry.node.kind = Kind::Document;
    entry.node.home = Some("home".into());
    entry.resource = Some(Resource {
        id: "x".into(),
        revision: "one".into(),
        editions: vec![Edition {
            language: "en".into(),
            edition: "x".into(),
            title: "secret".into(),
            body: "sensitive".into(),
        }],
        profiles: vec![],
        evidence: vec![],
        lifecycle: Lifecycle {
            visibility: Visibility::Public,
            editorial: Editorial::Approved,
            authority: Authority::Normative,
            applicability: Applicability::Current,
            implementation: Implementation::Unknown,
        },
        provenance: Provenance {
            source: "spec.md".into(),
            source_revision: "one".into(),
            actor: Actor::Human,
            rationale: String::new(),
            rejected_alternatives: vec![],
        },
    });
    snapshot.entries.insert("x".into(), entry);
    let c = project::visible(&snapshot);
    assert!(c.facts.is_empty());
    assert!(c.excluded.contains("spec.md"));
    snapshot
        .entries
        .get_mut("home")
        .unwrap()
        .governance
        .as_mut()
        .unwrap()
        .policy
        .visibility = Visibility::Public;
    assert_eq!(project::visible(&snapshot).facts.len(), 1);
}
