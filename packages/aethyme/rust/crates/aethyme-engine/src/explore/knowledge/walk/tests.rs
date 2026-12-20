use super::*;
fn graph() -> Catalog {
    let mut c = Catalog::default();
    for (id, links) in [
        ("root", vec!["feature", "hidden"]),
        ("feature", vec!["decision"]),
        ("decision", vec!["root"]),
        ("peer", vec!["hidden"]),
        ("test", vec!["decision"]),
        ("other", vec![]),
    ] {
        let mut item = aethyme_producers::native::discover("shared.md", "# title\nbody")
            .pop()
            .unwrap();
        item.id = id.into();
        item.references = links.into_iter().map(str::to_string).collect();
        item.fields
            .insert("edge:decision".into(), "verifies".into());
        c.facts.push(Fact {
            item,
            revision: "one".into(),
            language: "en".into(),
            origin: "declared",
            state: "current",
            authoritative: false,
            aliases: BTreeSet::new(),
        });
    }
    c
}
#[test]
fn shortest_direction_is_explained_without_bridging_hidden_or_colocated_records() {
    let c = graph();
    let result = rank::search(&c, "root", "why", 12);
    let rows = result["citations"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    let t = rows.iter().find(|r| r["id"] == "test").unwrap();
    assert_eq!(
        t["via"],
        json!({"id":"decision","direction":"incoming","hops":2,"relation":"verifies"})
    );
    assert_eq!(rows[0]["id"], "root");
    assert!(rows.iter().all(|r| r["id"] != "peer" && r["id"] != "other"));
    let r = rank::search(&c, "root", "neighborhood", 12);
    assert_eq!(r["citations"].as_array().unwrap().len(), 3);
    assert_eq!(r["traversal_truncated"], false);
}
#[test]
fn bounded_and_historical_walks_do_not_infer_current_dependencies() {
    let mut c = graph();
    c.facts[2].item.historical = true;
    let walk = expand(&c, &BTreeSet::from([0]), "impact");
    assert!(!walk.via.contains_key(&4));
    let walk = expand(&c, &(0..MAX_VISITS + 1).collect(), "why");
    assert!(walk.truncated);
    assert!(expand(&c, &BTreeSet::from([0]), "read").via.is_empty());
}
