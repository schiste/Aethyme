use super::*;
mod selections;

#[test]
fn no_implicit_clearance() {
    let mut c = Catalog::default();
    let path = vec!["src/api.rs".to_string()];
    assert_eq!(assess(&c, &path, None, "r", &BTreeSet::new())["pending"], 1);
    assert_eq!(
        assess(
            &c,
            &path,
            Some("mechanical rename only"),
            "r",
            &BTreeSet::new()
        )["justified_noop"],
        true
    );
    let mut item = aethyme_producers::native::discover("src/api.rs", "// contract")
        .pop()
        .unwrap();
    item.id = "feature".into();
    c.facts.push(Fact {
        item,
        revision: "r".into(),
        language: "en".into(),
        origin: "declared",
        state: "current",
        authoritative: true,
        aliases: BTreeSet::new(),
    });
    let report = assess(
        &c,
        &path,
        Some("mechanical rename only"),
        "r",
        &BTreeSet::new(),
    );
    assert_eq!(report["review"]["feature"], "human_review");
    assert_eq!(report["justified_noop"], false);
    assert!(report["packet"][0]["draft_update"].is_null());
    c.facts[0].authoritative = false;
    let report = assess(
        &c,
        &["src/api.rs".to_owned(), "guide.md".to_owned()],
        None,
        "new",
        &BTreeSet::new(),
    );
    assert_eq!(report["unclassified"], true);
    assert_eq!(report["pending"], 2);
    assert_eq!(report["packet"][0]["draft_update"]["base_revision"], "new");
    assert_eq!(report["packet"][0]["impact_request"]["request"], "feature");
    assert_eq!(report["publication_authorized"], false);
}
