//! Each request operation against a curated catalogue.
use super::*;
use crate::knowledge_service::test_support::*;

fn name(test: &str) -> String {
    format!("{}::{test}", module_path!())
}

fn call(root: &Path, operation: &str, fields: Value, write: bool) -> Value {
    let mut request = json!({"schema_version":1,"operation":operation});
    for (key, value) in fields.as_object().unwrap() {
        request[key] = value.clone();
    }
    handle(root, &request.to_string(), write)
}

#[test]
fn reading_operations_are_pinned_paged_and_bounded() {
    if !isolated(
        &name("reading_operations_are_pinned_paged_and_bounded"),
        ALL,
    ) {
        return;
    }
    let (_dir, root, ids) = catalogue();
    let revision = store::load(&root).unwrap().revision;
    let id = ids[0].as_str();
    let at = |request: &str| json!({"revision":revision,"request":request});
    let read = |op: &str, fields: Value| call(&root, op, fields, false);

    for op in [
        "read",
        "search",
        "impact",
        "neighborhood",
        "context",
        "explain",
    ] {
        let reply = read(op, at(id));
        assert_eq!(reply["ok"], true, "{op}: {reply}");
        assert_eq!(reply["revision"], revision.as_str(), "{op}");
        // Impact and neighborhood may list a dependent record first.
        let cited = reply["result"]["citations"].as_array().unwrap();
        assert!(cited.iter().any(|c| c["id"] == id), "{op}: {reply}");
    }
    assert_eq!(read("verify", json!({"revision":revision}))["status"], "ok");
    assert_eq!(read("verify", json!({"revision":"old"}))["status"], "stale");

    for (op, fields, status) in [
        ("read", json!({"revision":"old","request":id}), "stale"),
        ("read", at(" "), "invalid"),
        ("read", at(&"x".repeat(2049)), "invalid"),
        (
            "read",
            json!({"revision":revision,"request":id,"limit":0}),
            "invalid",
        ),
        (
            "read",
            json!({"revision":revision,"request":id,"limit":33}),
            "invalid",
        ),
        (
            "read",
            json!({"revision":revision,"request":id,"cursor":32}),
            "invalid",
        ),
        (
            "read",
            json!({"revision":revision,"request":id,"cursor":9}),
            "invalid",
        ),
        (
            "read",
            json!({"revision":revision,"request":id,"mutation":"{}"}),
            "invalid",
        ),
        (
            "read",
            json!({"revision":revision,"request":id,"edit":{"action":"inspect"}}),
            "invalid",
        ),
        ("obligations", at("not a list"), "invalid"),
        ("export", at(&json!(vec!["a"; 257]).to_string()), "invalid"),
        (
            "export",
            at(&json!(["a".repeat(513)]).to_string()),
            "invalid",
        ),
        ("export", at(&json!(["absent"]).to_string()), "unavailable"),
        ("handoff", at(id), "invalid"),
        (
            "handoff",
            json!({"revision":revision,"request":id,"target":" "}),
            "invalid",
        ),
        (
            "handoff",
            json!({"revision":revision,"request":id,"target":"a\nb"}),
            "invalid",
        ),
        (
            "handoff",
            json!({"revision":revision,"request":id,"target":"x".repeat(161)}),
            "invalid",
        ),
        (
            "handoff",
            json!({"revision":revision,"request":id,"target":"peer","cursor":1}),
            "invalid",
        ),
        (
            "handoff",
            json!({"revision":revision,"request":"Build queue","target":"peer"}),
            "unavailable",
        ),
        ("brief", json!({"request":""}), "invalid"),
        ("brief", json!({"request":"queue","cursor":1}), "invalid"),
        (
            "brief",
            json!({"request":"queue","mutation":"{}"}),
            "invalid",
        ),
        (
            "brief",
            json!({"request":"queue","revision":"old"}),
            "stale",
        ),
        ("telemetry", json!({"revision":"old"}), "stale"),
    ] {
        let reply = read(op, fields.clone());
        assert_eq!(reply["status"], status, "{op} {fields}: {reply}");
        assert_eq!(reply["ok"], false);
    }

    let first = read(
        "search",
        json!({"revision":revision,"request":"queue checks","limit":1}),
    );
    assert_eq!(first["next_cursor"], 1, "{first}");
    assert_eq!(first["result"]["citations"].as_array().unwrap().len(), 1);
    let artifact = read("artifact", at(id));
    assert!(
        artifact["result"]["html"]
            .as_str()
            .unwrap()
            .starts_with("<!doctype html>")
    );
    let review = read("review", at(id));
    assert_eq!(review["result"]["actions"], json!([]));
    assert_eq!(review["result"]["requires_human"], true);
    assert_eq!(
        call(&root, "review", at(id), true)["result"]["actions"],
        json!(["propose"])
    );
    let handoff = read(
        "handoff",
        json!({"revision":revision,"request":id,"target":"peer"}),
    );
    assert_eq!(handoff["result"]["target"], "peer");
    assert_eq!(handoff["result"]["executed"], false);
    assert_eq!(handoff["result"]["pinned_revision"], revision.as_str());
    assert_eq!(handoff["result"]["citations"].as_array().unwrap().len(), 1);

    let export = read("export", at(&json!([id]).to_string()));
    assert_eq!(export["result"]["manifest"]["sources"][0]["id"], id);
    let review = read("obligations", at(&json!(["NOTES.md"]).to_string()));
    assert_eq!(review["status"], "partial", "{review}");
    assert!(review["result"]["pending"].as_u64().unwrap() > 0);
    let none = read(
        "obligations",
        json!({"revision":revision,"request":"[]","noop_reason":"mechanical rename only"}),
    );
    assert_eq!(none["status"], "ok");
    let old = read("obligations", json!({"revision":"old","request":"[]"}));
    assert_eq!(old["status"], "stale");

    let brief = read("brief", json!({"request":"always queue builds"}));
    assert_eq!(
        brief["result"]["untrusted_evidence"][0]["id"], id,
        "{brief}"
    );
    assert_eq!(
        brief["result"]["followups"][0]["revision"],
        revision.as_str()
    );
    let missing = read("brief", json!({"request":"zebra","revision":revision}));
    assert_eq!(missing["status"], "partial");
    assert_eq!(missing["result"]["status"], "missing");

    let long = handle(&root, &" ".repeat(65537), false);
    assert_eq!(long["status"], "invalid");
    assert!(long["detail"].as_str().unwrap().contains("limit of 65536"));
    std::fs::write(root.join(".aethyme/knowledge/manifest.json"), "torn").unwrap();
    for (op, fields) in [
        ("capabilities", json!({})),
        ("read", at(id)),
        ("brief", json!({"request":"queue"})),
        ("health", json!({"revision":revision})),
        ("export", at(&json!([id]).to_string())),
    ] {
        assert_eq!(read(op, fields)["status"], "unavailable", "{op}");
    }
}

#[test]
fn coverage_is_reported_when_measurement_is_on() {
    let mut env = ALL.to_vec();
    env.push(("AETHYME_KNOWLEDGE_M0", "1"));
    if !isolated(&name("coverage_is_reported_when_measurement_is_on"), &env) {
        return;
    }
    let (_dir, root, ids) = catalogue();
    let revision = store::load(&root).unwrap().revision;
    for (op, fields, terminal) in [
        ("capabilities", json!({}), "success"),
        (
            "read",
            json!({"revision":revision,"request":ids[0]}),
            "partial",
        ),
        ("propose", json!({}), "refusal"),
        ("nonsense", json!({}), "failure"),
    ] {
        let coverage = call(&root, op, fields, false)["knowledge_coverage"].clone();
        assert_eq!(coverage["terminal"], terminal, "{op}");
        assert_eq!(coverage["open"], 0);
        assert!(coverage["observed"].as_u64().unwrap() <= coverage["expected"].as_u64().unwrap());
    }
}

/// A canonical K2 request line, as a client builds it.
fn mutation(revision: &str, changes: &[store::Change]) -> String {
    let request = store::Request {
        expected_revision: revision.into(),
        idempotency_key: "operator-test".into(),
        changes: changes.to_vec(),
    };
    let mut value = serde_json::to_value(request).unwrap();
    strip_nulls(&mut value);
    format!("{value}\n")
}

fn strip_nulls(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(strip_nulls),
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().for_each(strip_nulls);
        }
        _ => {}
    }
}

#[test]
fn mutations_need_both_grants_a_matching_operation_and_the_current_revision() {
    if !isolated(
        &name("mutations_need_both_grants_a_matching_operation_and_the_current_revision"),
        ALL,
    ) {
        return;
    }
    use aethyme_graph_schema::knowledge::{Edge, Relation, profiles::Editorial};
    let (_dir, root, ids) = catalogue();
    let snapshot = store::load(&root).unwrap();
    let revision = snapshot.revision.clone();
    let mut lifecycle = snapshot.entries[&ids[0]]
        .resource
        .as_ref()
        .unwrap()
        .lifecycle
        .clone();
    lifecycle.editorial = Editorial::InReview;
    let submit = store::Change::Transition {
        id: ids[0].clone(),
        revision: "submitted".into(),
        lifecycle,
    };
    let link = store::Change::Link {
        edge: Edge {
            from: ids[0].clone(),
            to: ids[1].clone(),
            relation: Relation::Related,
            qualifier: None,
        },
    };
    let line = mutation(&revision, std::slice::from_ref(&submit));
    let fields = |line: &str| json!({"revision":revision,"mutation":line});
    let write = |op: &str, fields: Value| call(&root, op, fields, true);

    assert_eq!(
        call(&root, "transition", fields(&line), false)["status"],
        "denied"
    );
    for (op, fields, status) in [
        ("transition", json!({"revision":revision}), "invalid"),
        ("transition", fields("{}"), "invalid"),
        (
            "transition",
            json!({"revision":"old","mutation":line}),
            "invalid",
        ),
        (
            "transition",
            fields(&mutation(&revision, &[submit.clone(), link.clone()])),
            "invalid",
        ),
        ("link", fields(&line), "denied"),
        ("propose", fields(&line), "denied"),
    ] {
        assert_eq!(write(op, fields.clone())["status"], status, "{op} {fields}");
    }
    let mut approve = snapshot.entries[&ids[0]]
        .resource
        .as_ref()
        .unwrap()
        .lifecycle
        .clone();
    approve.editorial = Editorial::Approved;
    let forbidden = store::Change::Transition {
        id: ids[0].clone(),
        revision: "approved".into(),
        lifecycle: approve,
    };
    let refused = write("transition", fields(&mutation(&revision, &[forbidden])));
    assert_eq!(refused["status"], "denied");
    assert_eq!(store::load(&root).unwrap().revision, revision);

    let preview = write("preview", fields(&line));
    assert_eq!(preview["result"]["preview"], true, "{preview}");
    assert_eq!(preview["revision"], revision.as_str());
    assert_eq!(store::load(&root).unwrap().revision, revision);

    let applied = write("transition", fields(&line));
    assert_eq!(applied["status"], "ok", "{applied}");
    assert_eq!(applied["result"]["duplicate"], false);
    let next = store::load(&root).unwrap().revision;
    assert_eq!(applied["revision"], next.as_str());
    assert_ne!(next, revision);
    // Replaying the same request is reported, and anything else is stale.
    let replay = write("transition", fields(&line));
    assert_eq!(replay["result"]["duplicate"], true, "{replay}");
    let other = store::Request {
        expected_revision: revision.clone(),
        idempotency_key: "another".into(),
        changes: vec![link],
    };
    let mut value = serde_json::to_value(other).unwrap();
    strip_nulls(&mut value);
    assert_eq!(
        write("link", fields(&format!("{value}\n")))["status"],
        "stale"
    );
    assert_eq!(store::load(&root).unwrap().revision, next);
}

#[test]
fn a_page_is_marked_partial_and_its_artifact_escapes_evidence() {
    use super::super::dispatch::page;
    assert_eq!(page(json!({}), 0, 1, false), error("unavailable"));
    let view = |extra: Value| {
        let mut view = json!({"revision":"r","citations":[{"title":"<b>&"}]});
        for (key, value) in extra.as_object().unwrap() {
            view[key] = value.clone();
        }
        view
    };
    for degraded in [
        json!({"traversal_truncated":true}),
        json!({"trust_policy":{"degraded":true}}),
        json!({"omitted":1}),
    ] {
        assert_eq!(page(view(degraded), 0, 1, false)["status"], "partial");
    }
    let artifact = page(view(json!({})), 0, 1, true);
    assert_eq!(artifact["status"], "ok");
    let html = artifact["result"]["html"].as_str().unwrap();
    assert!(
        html.contains("&lt;b&gt;&amp;") && !html.contains("<b>"),
        "{html}"
    );
    assert_eq!(page(view(json!({})), 2, 1, false), error("invalid"));
}
