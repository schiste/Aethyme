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

#[test]
fn task_briefs_keep_direct_matches_ahead_of_related_pages() {
    let mut c = graph();
    c.facts[0].item.title = "queue retries and limits".into();
    c.facts[3].item.title = "queue retries".into();
    c.facts[5].item.title = "limits".into();
    let result = rank::search(&c, "queue retries limits", "reading-list", 3);
    let rows = result["citations"].as_array().unwrap();
    let ids: Vec<_> = rows.iter().map(|row| row["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["root", "peer", "other"]);
    // An approved record does not displace a better match, and wins a tie.
    c.facts[5].authoritative = true;
    let ranked = rank::search(&c, "queue retries limits", "reading-list", 3);
    assert_eq!(ranked["citations"][0]["id"], "root");
    assert_eq!(ranked["citations"][2]["id"], "other");
    c.facts[5].item.title = "queue retries".into();
    let tied = rank::search(&c, "queue retries limits", "reading-list", 3);
    assert_eq!(tied["citations"][1]["id"], "other");
    assert_eq!(tied["citations"][2]["id"], "peer");
    let single = rank::search(&c, "root", "reading-list", 3);
    assert_eq!(single["citations"][0]["id"], "root");
    assert_eq!(single["citations"][1]["via"]["hops"], 1);
}
