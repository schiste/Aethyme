//! Optional CLI-only projection. Keep trust and timeout signals in context.
//! Never interpolate untrusted paths or titles as unescaped terminal text.
use serde_json::{Value, json};

pub(crate) fn project(reply: &Value) -> Value {
    let rows = |r: &Value| {
        let spans = r["citations"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| {
                json!([
                    h["path"],
                    h["start_line"],
                    h["end_line"],
                    h["title"],
                    h["status"],
                    h["also"]
                        .as_object()
                        .map(|also| [&also["start_line"], &also["end_line"]])
                ])
            })
            .collect::<Vec<_>>();
        let o = &r["observability"];
        json!({"spans": spans, "timed_out":o["native_scan"]["timed_out"], "incomplete":o["incomplete"]})
    };
    let results = match reply["results"].as_array() {
        Some(batch) => batch.iter().map(rows).collect::<Vec<_>>(),
        None => vec![rows(reply)],
    };
    json!({"schema_version":1,"operation":reply["operation"],"revision":reply["revision"],
        "advisory_only":true,"safe_to_use_as_answer":false,"ci_narrowing":false,
        "columns":["path","start_line","end_line","title","status","also"],
        "cache":reply["observability"]["cache"],"requested":reply["requested"].as_u64().unwrap_or(1),
        "completed":results.len(),"results":results})
}

#[test]
fn brief_preserves_uncertainty_and_does_not_repeat_source_text() {
    let r = json!({"operation":"search-batch","requested":2,"results":[{
        "observability":{"incomplete":true,"native_scan":{"timed_out":true}},
        "citations":[{"path":"one.md","start_line":7,"end_line":9,"title":"topic","status":"archived","also":{"start_line":20,"end_line":24,"title":"next"},"excerpt":"long body"}]}]});
    let out = project(&r);
    assert_eq!(out["completed"], 1);
    assert_eq!(out["requested"], 2);
    assert_eq!(
        out["results"][0]["spans"][0],
        json!(["one.md", 7, 9, "topic", "archived", [20, 24]])
    );
    assert_eq!(out["results"][0]["timed_out"], true);
    assert_eq!(out["safe_to_use_as_answer"], false);
    assert!(!out.to_string().contains("long body"));
}
