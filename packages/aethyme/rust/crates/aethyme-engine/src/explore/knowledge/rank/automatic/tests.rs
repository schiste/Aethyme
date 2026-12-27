use super::*;
use aethyme_graph_schema::knowledge::{
    Kind, Layer, Node, Visibility,
    domains::{Domain, Policy},
};

const FILLER: &str = "Make sure the session keeps its change and report the result.";

/// Sixteen public records that share ordinary words, two of them about
/// something particular.
fn snapshot() -> Snapshot {
    let mut snapshot = Snapshot::default();
    snapshot.entries.insert(
        "home".into(),
        store::Entry {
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
                    visibility: Visibility::Public,
                    denied: BTreeSet::new(),
                },
            }),
            resource: None,
            terms: None,
            links: BTreeSet::new(),
        },
    );
    for n in 0..14 {
        add(
            &mut snapshot,
            &format!("filler{n}"),
            &format!("Habit {n}"),
            FILLER,
            false,
        );
    }
    add(
        &mut snapshot,
        "leases",
        "Path leases",
        "A lease conflict informs the peer and never blocks an edit.",
        false,
    );
    add(
        &mut snapshot,
        "quota",
        "Mirror quota",
        "The mirror refuses uploads above the quota.",
        false,
    );
    snapshot
}

fn add(snapshot: &mut Snapshot, id: &str, title: &str, body: &str, approved: bool) {
    let path = format!("docs/{id}.md");
    let (editorial, authority) = if approved {
        ("approved", "normative")
    } else {
        ("draft", "advisory")
    };
    let entry = json!({"node":{"id":id,"kind":"requirement","layer":"intent","home":"home","partial":false,
            "source":{"path":path,"revision":"one","start_line":1,"end_line":1},"profile":{"id":id,"revision":"one"}},
        "governance":null,"terms":null,"links":[],
        "resource":{"id":id,"revision":"one",
            "lifecycle":{"editorial":editorial,"applicability":"current","implementation":"not_applicable","authority":authority,"visibility":"public"},
            "provenance":{"source":path,"source_revision":"one","actor":"automation","rationale":"Selected public document excerpt"},
            "editions":[{"language":"en","edition":"source","title":title,"body":body}]}});
    let entry = serde_json::from_value(entry).unwrap();
    snapshot.entries.insert(id.into(), entry);
}

fn words(root: &Path, snapshot: &Snapshot, request: &str, held: &[String]) -> Value {
    let rules = rules::Rules::default();
    select(root, snapshot, &rules, Ask::Words(request), held)
}

fn ids(output: &Value) -> Vec<&str> {
    let rows = output["citations"].as_array().unwrap();
    rows.iter().map(|r| r["id"].as_str().unwrap()).collect()
}

#[test]
fn ordinary_words_are_not_a_match_but_particular_ones_are() {
    let dir = tempfile::tempdir().unwrap();
    let catalogue = snapshot();
    let ask = |request: &str| words(dir.path(), &catalogue, request, &[]);
    let unrelated = ask("make the session button report a blue change");
    assert!(ids(&unrelated).is_empty(), "{unrelated}");
    // The broad ranking would have accepted the filler records.
    assert!(unrelated["weak_dropped"].as_u64().unwrap() >= 14);
    assert!(ids(&ask("paint the quota screen")).is_empty());
    assert_eq!(ids(&ask("what happens on a lease conflict")), ["leases"]);
    assert_eq!(ids(&ask("open docs/quota.md, please")), ["quota"]);
}

#[test]
fn held_records_report_removal_and_changed_source() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("docs")).unwrap();
    std::fs::write(dir.path().join("docs/leases.md"), "Rewritten.\n").unwrap();
    let held = ["leases".to_string(), "removed".to_string()];
    let output = words(dir.path(), &snapshot(), "unrelated words", &held);
    assert!(ids(&output).is_empty());
    assert_eq!(output["held"]["leases"]["source_check"], "changed");
    assert!(output["held"].get("removed").is_none());
}

#[test]
fn approval_breaks_a_tie_and_never_beats_a_better_match() {
    let dir = tempfile::tempdir().unwrap();
    let mut catalogue = snapshot();
    let weak = "A lease is mentioned here.";
    add(&mut catalogue, "a-weak", "Conflict habit", weak, true);
    let ask = "a lease conflict informs the peer";
    let output = words(dir.path(), &catalogue, ask, &[]);
    assert_eq!(ids(&output), ["leases", "a-weak"]);
    for (id, approved) in [("m-draft", false), ("n-approved", true)] {
        add(
            &mut catalogue,
            id,
            "Frozen mirror",
            "Stays frozen.",
            approved,
        );
    }
    let output = words(dir.path(), &catalogue, "frozen mirror", &[]);
    assert_eq!(ids(&output)[..2], ["n-approved", "m-draft"]);
}

#[test]
fn two_words_of_a_subject_match_even_when_many_records_use_them() {
    let dir = tempfile::tempdir().unwrap();
    let mut catalogue = snapshot();
    for n in 0..4 {
        let id = format!("note{n}");
        add(
            &mut catalogue,
            &id,
            "Note",
            "About a path and a lease.",
            false,
        );
    }
    let output = words(dir.path(), &catalogue, "how do path leases behave", &[]);
    assert_eq!(ids(&output), ["leases"]);
}

#[test]
fn a_record_for_people_is_never_given_unasked_but_stays_held() {
    let dir = tempfile::tempdir().unwrap();
    let file = rules::file(dir.path());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let text = r#"{"schema_version":1,"people_only":["docs/quota.md"]}"#;
    std::fs::write(&file, text).unwrap();
    let rules = rules::load(&file).unwrap();
    let (catalogue, quota) = (snapshot(), ["quota".to_string()]);
    let words = "the mirror quota refuses uploads";
    let open = rules::Rules::default();
    let given = select(dir.path(), &catalogue, &open, Ask::Words(words), &[]);
    assert_eq!(ids(&given), ["quota"]);
    for ask in [Ask::Words(words), Ask::Records(&quota)] {
        let output = select(dir.path(), &catalogue, &rules, ask, &[]);
        assert!(ids(&output).is_empty(), "{output}");
    }
    // Shown before the rule existed: still true, so not withdrawn.
    let output = select(dir.path(), &catalogue, &rules, Ask::Words(words), &quota);
    assert_eq!(output["held"]["quota"]["id"], "quota");
}

#[test]
fn governing_records_need_no_matching_words() {
    let dir = tempfile::tempdir().unwrap();
    let mut catalogue = snapshot();
    add(&mut catalogue, "z-rule", "Frozen", "Stays frozen.", true);
    let asked = ["leases", "gone", "z-rule"].map(str::to_string);
    let rules = rules::Rules::default();
    let output = select(dir.path(), &catalogue, &rules, Ask::Records(&asked), &[]);
    assert_eq!(ids(&output), ["z-rule", "leases"]);
    assert_eq!(output["citations"][0]["audience"], "public");
    // One already shown leaves its place to the next.
    let held = &asked[2..];
    let output = select(dir.path(), &catalogue, &rules, Ask::Records(&asked), held);
    assert_eq!(ids(&output), ["leases"]);
}
