//! Who may be served: snapshots bound for a companion, automatic delivery,
//! operator enrollment and the draft-only write rule.
use super::*;
use crate::knowledge_service::test_support::*;
use aethyme_graph_schema::knowledge::{
    Edge, Relation,
    profiles::{Authority, Editorial, Profile},
};
use std::path::PathBuf;
use store::Change;

fn name(test: &str) -> String {
    format!("{}::{test}", module_path!())
}

#[test]
fn only_advisory_drafts_may_be_linked_submitted_or_proposed() {
    let mut official = record("official", "Official", "Body");
    let lifecycle = &mut official.resource.as_mut().unwrap().lifecycle;
    lifecycle.authority = Authority::Normative;
    lifecycle.editorial = Editorial::Approved;
    let mut proposed = record("proposed", "Proposed", "Body");
    proposed.resource.as_mut().unwrap().profiles = vec![Profile::Proposal("a".into())];
    let snap = snapshot(vec![
        record("a", "A", "Body"),
        record("b", "B", "Body"),
        official,
        proposed.clone(),
    ]);
    let link = |from: &str, to: &str, relation| Change::Link {
        edge: Edge {
            from: from.into(),
            to: to.into(),
            relation,
            qualifier: None,
        },
    };
    let mut snap = snap;
    let mut steering = record("steering", "Steering", "Body");
    steering.resource.as_mut().unwrap().profiles = vec![Profile::Vision("v".into())];
    snap.entries.insert("steering".into(), steering);
    let allowed = |change: &Change| protected::allowed(&snap, change);
    assert!(allowed(&link("a", "b", Relation::References)));
    assert!(allowed(&link("a", "b", Relation::Related)));
    assert!(allowed(&link("proposed", "a", Relation::Related)));
    assert!(!allowed(&link("steering", "a", Relation::Related)));
    for (from, to, relation) in [
        ("a", "b", Relation::Supersedes),
        ("official", "b", Relation::References),
        ("a", "official", Relation::References),
        ("absent", "b", Relation::References),
        ("a", "home", Relation::References),
    ] {
        assert!(!allowed(&link(from, to, relation)), "{from} {to}");
    }
    let transition = |id: &str, editorial| {
        let mut lifecycle = record("a", "A", "Body").resource.unwrap().lifecycle;
        lifecycle.editorial = editorial;
        Change::Transition {
            id: id.into(),
            revision: "next".into(),
            lifecycle,
        }
    };
    assert!(allowed(&transition("a", Editorial::InReview)));
    assert!(!allowed(&transition("a", Editorial::Approved)));
    assert!(!allowed(&transition("official", Editorial::InReview)));

    let propose = |entry: &store::Entry| Change::Propose {
        entry: Box::new(entry.clone()),
    };
    assert!(allowed(&propose(&proposed)));
    assert!(allowed(&propose(&record("c", "C", "Body"))));
    let mut claims = proposed.clone();
    claims.resource.as_mut().unwrap().lifecycle.authority = Authority::Normative;
    assert!(!allowed(&propose(&claims)));
    let mut linked = proposed.clone();
    linked.links.insert(Edge {
        from: "proposed".into(),
        to: "a".into(),
        relation: Relation::References,
        qualifier: None,
    });
    assert!(!allowed(&propose(&linked)));
    assert!(!allowed(&Change::Create {
        entry: Box::new(proposed)
    }));
}

#[test]
fn a_bound_snapshot_serves_only_its_scope_without_its_own_catalogue() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let (scope, bound) = (base.join("scope"), base.join("bound"));
    std::fs::create_dir_all(&scope).unwrap();
    std::fs::create_dir_all(&bound).unwrap();
    let scope_name = scope.to_str().unwrap().to_owned();
    let bound_name = bound.to_str().unwrap().to_owned();
    let env = [
        ("AETHYME_KNOWLEDGE_READ_SNAPSHOT", bound_name.as_str()),
        ("AETHYME_KNOWLEDGE_READ_SCOPE", scope_name.as_str()),
    ];
    if !isolated(
        &name("a_bound_snapshot_serves_only_its_scope_without_its_own_catalogue"),
        &env,
    ) {
        return;
    }
    let bound = PathBuf::from(std::env::var_os("AETHYME_KNOWLEDGE_READ_SNAPSHOT").unwrap());
    let scope = PathBuf::from(std::env::var_os("AETHYME_KNOWLEDGE_READ_SCOPE").unwrap());
    assert_eq!(companion::select(&scope), Some(bound.clone()));
    assert_eq!(companion::select(&bound), None);
    assert_eq!(companion::checkout(&bound), scope);
    assert_eq!(companion::checkout(&scope), scope);
    assert_eq!(
        context::rules::file(&scope),
        bound.join(".aethyme/knowledge/delivery.json")
    );
    // A checkout with its own catalogue keeps it.
    std::fs::create_dir_all(scope.join(".aethyme/knowledge")).unwrap();
    assert_eq!(companion::select(&scope), None);
    std::fs::remove_dir_all(&bound).unwrap();
    std::fs::remove_dir_all(scope.join(".aethyme")).unwrap();
    assert_eq!(companion::select(&scope), None);
}

#[test]
fn automatic_context_is_added_to_a_pack_only_when_both_switches_are_on() {
    let mut env = ALL.to_vec();
    env.push(("AETHYME_KNOWLEDGE_K6_AUTO", "1"));
    if !isolated(
        &name("automatic_context_is_added_to_a_pack_only_when_both_switches_are_on"),
        &env,
    ) {
        return;
    }
    let (_dir, root, ids) = catalogue();
    assert!(context::enabled(&root));
    let view = context::collect(&root, "always queue builds").unwrap();
    assert_eq!(view["untrusted_evidence"][0]["id"], ids[0], "{view}");
    let raw = r#"{"files":[]}"#;
    let packed: Value =
        serde_json::from_str(&context::pack(&root, "always queue builds", raw.into())).unwrap();
    assert_eq!(packed["files"], json!([]));
    assert_eq!(
        packed["knowledge_context"]["untrusted_evidence"][0]["id"],
        ids[0]
    );
    for untouched in ["[1]", "not json"] {
        assert_eq!(context::pack(&root, "queue", untouched.into()), untouched);
    }
    std::fs::write(root.join(".aethyme/knowledge/manifest.json"), "torn").unwrap();
    let (view, known) = context::held::collect(&root, context::held::Ask::Words("queue"), &[]);
    assert_eq!(view["status"], "unavailable");
    assert_eq!(view["safe_to_use_as_answer"], false);
    assert_eq!(known, json!({}));
}

#[test]
fn without_the_automatic_switch_a_pack_is_byte_for_byte() {
    if !isolated(
        &name("without_the_automatic_switch_a_pack_is_byte_for_byte"),
        ALL,
    ) {
        return;
    }
    let root = Path::new("/missing");
    assert!(!context::enabled(root));
    assert_eq!(context::collect(root, "queue"), None);
    assert_eq!(context::pack(root, "queue", "{ }".into()), "{ }");
}

#[test]
fn a_large_record_is_abridged_to_fit_automatic_delivery() {
    let row = |id: &str| {
        json!({"id":id,"origin":"declared","audience":"public","title":"T","excerpt":"é".repeat(600),
            "summary":"s".repeat(900),"path":"a.md"})
    };
    let view = context::bounded(&json!({"revision":"r","citations":[row("one")]}));
    let item = &view["untrusted_evidence"][0];
    assert_eq!(item["abridged"], true);
    assert_eq!(item["excerpt"], "é".repeat(180));
    assert!(item.get("summary").is_none());
    let followups = view["followups"].as_array().unwrap();
    assert_eq!(followups.len(), 3);
    assert_eq!(
        followups[0],
        json!({"schema_version":1,"operation":"read","request":"one","revision":"r"})
    );
    let huge = json!({"id":"","origin":"declared","audience":"public","excerpt":"x".repeat(5000)});
    let none = context::bounded(&json!({"citations":[huge]}));
    assert_eq!(
        (&none["status"], &none["omitted"]),
        (&json!("missing"), &json!(1))
    );
    assert!(
        none["next_action"]
            .as_str()
            .unwrap()
            .starts_with("No citation fit")
    );
}

#[test]
fn enrollment_creates_private_domains_once_and_mints_unreserved_ids() {
    if !isolated(
        &name("enrollment_creates_private_domains_once_and_mints_unreserved_ids"),
        ALL,
    ) {
        return;
    }
    let (_dir, root) = repo(&[]);
    std::env::set_current_dir(&root).unwrap();
    let call =
        |args: &[&str]| enrollment::run(&args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    assert_eq!(call(&["enroll", "product"]), error("denied"));
    let early = call(&["mint-id", "--allow-write", "initial", "document", "guide"]);
    assert_eq!(early, error("stale"));
    assert_eq!(call(&["rewrite", "--allow-write"]), error("invalid"));
    assert_eq!(call(&["enroll", "--allow-write"]), error("invalid"));
    assert_eq!(store::load(&root).unwrap().revision, "initial");

    let done = call(&["enroll", "--allow-write", "product", "queue"]);
    assert_eq!(done["status"], "ok", "{done}");
    assert_eq!(done["result"]["visibility"], "private");
    let catalogue = store::load(&root).unwrap();
    assert_eq!(done["revision"], catalogue.revision.as_str());
    assert_eq!(catalogue.entries.len(), 2);
    assert_eq!(call(&["enroll", "--allow-write", "other"]), error("stale"));

    let revision = catalogue.revision.as_str();
    let minted = call(&["mint-id", "--allow-write", revision, "document", "guide"]);
    assert_eq!(minted["result"]["reserved"], false);
    let id = minted["result"]["id"].as_str().unwrap();
    assert!(id.starts_with("document_guide_"), "{id}");
    assert_eq!(store::load(&root).unwrap().revision, catalogue.revision);
    for (args, status) in [
        (
            &["mint-id", "--allow-write", "old", "document", "guide"][..],
            "stale",
        ),
        (
            &["mint-id", "--allow-write", revision, "poem", "guide"][..],
            "invalid",
        ),
        (
            &["mint-id", "--allow-write", revision, "document", "a/b"][..],
            "invalid",
        ),
        (&["mint-id", "--allow-write", revision][..], "invalid"),
    ] {
        assert_eq!(call(args), error(status), "{args:?}");
    }
    std::fs::write(root.join(".aethyme/knowledge/manifest.json"), "torn").unwrap();
    assert_eq!(
        call(&["enroll", "--allow-write", "x"]),
        error("unavailable")
    );
    let nested = root.join("nested");
    std::fs::create_dir(&nested).unwrap();
    std::env::set_current_dir(&nested).unwrap();
    assert_eq!(call(&["enroll", "--allow-write", "x"]), error("denied"));
}

#[cfg(unix)]
#[test]
fn enrollment_reports_storage_it_cannot_write_or_find() {
    if !isolated(
        &name("enrollment_reports_storage_it_cannot_write_or_find"),
        ALL,
    ) {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let (dir, root) = repo(&[]);
    std::env::set_current_dir(&root).unwrap();
    let args: Vec<String> = ["enroll", "--allow-write", "product"]
        .map(String::from)
        .into();
    let mode = |mode| {
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o500);
    let refused = enrollment::run(&args);
    mode(0o700);
    assert_eq!(refused, error("unavailable"));
    assert_eq!(store::load(&root).unwrap().revision, "initial");
    let gone = dir.path().join("gone");
    std::fs::create_dir(&gone).unwrap();
    std::env::set_current_dir(&gone).unwrap();
    std::fs::remove_dir(&gone).unwrap();
    assert_eq!(enrollment::run(&args), error("unavailable"));
}
