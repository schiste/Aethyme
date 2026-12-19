use super::*;

fn graph() -> Graph {
    let nodes = [
        ("a", Kind::Domain, None),
        ("b", Kind::Domain, None),
        ("c", Kind::Symbol, Some("a")),
        ("d", Kind::Requirement, Some("b")),
    ]
    .into_iter()
    .map(|(id, kind, home)| Node {
        id: id.into(),
        kind,
        layer: if kind == Kind::Symbol {
            Layer::Observed
        } else {
            Layer::Intent
        },
        home: home.map(String::from),
        partial: id == "d",
        source: None,
        profile: None,
    })
    .collect();
    let edges = [("c", "d"), ("d", "c")]
        .into_iter()
        .map(|(from, to)| Edge {
            from: from.into(),
            to: to.into(),
            relation: Relation::References,
            qualifier: Some("contract".into()),
        })
        .collect();
    Graph::rebuild(nodes, edges).unwrap()
}

#[test]
fn round_trip() {
    let graph = graph();
    let bytes = serde_json::to_vec(&graph).unwrap();
    let reloaded = serde_json::from_slice::<Graph>(&bytes)
        .unwrap()
        .checked()
        .unwrap();
    assert_eq!(graph, reloaded);
    assert_eq!(reloaded.incoming("d", Relation::References).count(), 1);
    assert_eq!(reloaded.audit().unresolved[&Kind::Requirement], 1);
    assert!(String::from_utf8(bytes).unwrap().contains("\"references\""));
}

#[test]
fn reject_invalid() {
    let mut g = graph();
    g.schema_version = 1;
    assert_eq!(
        g.clone().checked().unwrap_err().action,
        Some("upgrade_client_and_rebuild_from_sources")
    );
    g.schema_version = VERSION;
    for relation in [
        Relation::Contains,
        Relation::Supersedes,
        Relation::DerivedFrom,
        Relation::Broader,
        Relation::Related,
    ] {
        for edge in &mut g.edges {
            edge.relation = relation;
        }
        assert_eq!(g.clone().checked().is_ok(), relation == Relation::Related);
    }
    g.nodes.pop();
    assert_eq!(g.audit().dangling, 2);
}
