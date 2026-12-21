use super::*;

fn entry(id: &str, title: &str, text: &str) -> Fact {
    let mut item = aethyme_producers::native::discover("src/reference.rs", "// contract")
        .pop()
        .unwrap();
    item.id = id.into();
    item.title = title.into();
    item.text = text.into();
    Fact {
        item,
        revision: "r".into(),
        language: "en".into(),
        origin: "declared",
        state: "current",
        authoritative: false,
        aliases: BTreeSet::new(),
    }
}

#[test]
fn rare_whole_terms_outweigh_filler_and_substrings() {
    let mut c = Catalog::default();
    c.facts
        .push(entry("a", "Workspace", "a workspace displays the database"));
    c.facts
        .push(entry("b", "Workspace", "a workspace displays the log"));
    c.facts
        .push(entry("c", "Index", "rotate the workspace ledger"));
    let result = search(&c, "how do I rotate the workspace ledger?", "search", 3);
    assert_eq!(result["citations"][0]["id"], "c");
    assert!(
        search(&c, "base", "search", 3)["citations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(search(&c, "a", "search", 1)["citations"][0]["id"], "a");
}

#[test]
fn local_discovery_cannot_reweight_the_public_corpus() {
    let mut c = Catalog::default();
    c.facts.push(entry("a", "ledger", "ledger availability"));
    c.facts.push(entry("b", "fallback", "retry the import"));
    let terms = ["ledger", "import"];
    let before = scores(&c, &terms);
    let mut local = entry("x", "ledger", "ledger ledger ledger");
    local.origin = "native";
    c.facts.push(local);
    assert_eq!(&scores(&c, &terms)[..2], before);
}

#[test]
fn search_exposes_a_verbatim_late_passage_and_preserves_the_read() {
    let mut c = Catalog::default();
    let body = format!(
        "{}\n\nReconcile warehouse balances first.",
        "Unrelated overview. ".repeat(20)
    );
    c.facts.push(entry("id", "Inventory", &body));
    let hit = search(&c, "warehouse balances", "search", 1);
    let excerpt = hit["citations"][0]["excerpt"].as_str().unwrap();
    assert!(body.contains(excerpt) && excerpt.contains("warehouse balances"));
    assert_eq!(search(&c, "id", "read", 1)["citations"][0]["excerpt"], body);
}

#[test]
fn guides_require_their_own_evidence_and_never_outrank_the_anchor() {
    let mut c = Catalog::default();
    for id in ["root", "guide", "unrelated", "indirect"] {
        let mut f = entry(id, "Queue", "Worker");
        f.item
            .references
            .insert(if id == "indirect" { "guide" } else { "root" }.into());
        c.facts.push(f);
    }
    let mut scores = [30, 25, 0, 8];
    support::corroborate(&c, &mut scores);
    assert_eq!(scores, [30, 29, 0, 8]);
    c.facts[0].item.historical = true;
    let mut scores = [30, 0, 0, 0];
    support::corroborate(&c, &mut scores);
    assert_eq!(scores, [30, 0, 0, 0]);
}

#[test]
fn component_matches_are_bounded_and_keep_literals() {
    let mut m = Matches::default();
    count(
        "QueueWorker pairing queued Café",
        1,
        &["queue", "queueworker", "pair", "air", "café"],
        &mut m,
    );
    assert_eq!(m.freq[..5], [1, 1, 1, 0, 1]);
    assert_eq!(m.words, 4);
    assert_eq!(support::prefix("queueWorker"), None);
    assert_eq!(support::prefix("QueueWorker"), Some("Queue"));
}

#[test]
fn exact_title_outranks_a_saturated_text_match() {
    let q = "atomic exchange queue retry policy cancellation";
    let mut c = Catalog::default();
    c.facts
        .push(entry("other", "Related material", &q.repeat(24)));
    c.facts.push(entry("wanted", q, "Concise specification"));
    for i in 0..30 {
        c.facts
            .push(entry(&format!("item-{i}"), "General", "Unrelated note"));
    }
    let weights = scores(&c, &lexical::terms(q));
    assert_eq!(weights[0], 48);
    assert_eq!(search(&c, q, "search", 1)["citations"][0]["id"], "wanted");
}
