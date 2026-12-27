use super::*;
pub(in super::super) fn command() -> Value {
    let mut line = String::new();
    let data = std::io::stdin()
        .take(limits::REQUEST_BYTES as u64 + 1)
        .read_to_string(&mut line);
    match (
        std::env::current_dir(),
        data,
        serde_json::from_str::<Request>(&line),
    ) {
        (Ok(root), Ok(n), Ok(r)) if n <= limits::REQUEST_BYTES && r.operation == "editorial" => {
            handle(&root, &line, true)
        }
        (_, Ok(n), _) => {
            let allowed = limits::REQUEST_BYTES;
            let action = "Send a smaller request.";
            let _ = limits::check("bytes in the request (at least)", n, allowed, action);
            error("invalid")
        }
        _ => error("invalid"),
    }
}
pub(in super::super) fn schema() -> Value {
    json!({"type":"object","additionalProperties":false,"required":["action"],"properties":{
        "action":{"enum":["pending","inspect","propose","correct","amend","submit","return","approve","ratify","withdraw"]},
        "body":{"type":"string","maxLength":4096},"rationale":{"type":"string","maxLength":512},
        "proposal_id":{"type":["string","null"]},"confirm":{"type":["string","null"]}}})
}
pub(super) fn pending(
    s: &store::Snapshot,
    visible: &std::collections::BTreeSet<String>,
    after: &str,
) -> Value {
    let mut rows = Vec::new();
    let mut total = 0;
    for id in visible {
        if id.as_str() <= after {
            continue;
        }
        let e = &s.entries[id];
        let in_review = reviewable(e)
            && e.resource
                .as_ref()
                .is_some_and(|r| r.lifecycle.editorial == Editorial::InReview);
        if !plan::proposal(e) && !in_review {
            continue;
        }
        let Some(r) = &e.resource else { continue };
        if !matches!(
            r.lifecycle.editorial,
            Editorial::Draft | Editorial::InReview
        ) {
            continue;
        }
        total += 1;
        if rows.len() < 16 {
            rows.push(json!({"id":id,"title":r.editions[0].title.chars().take(160).collect::<String>(),"editorial":r.lifecycle.editorial}));
        }
    }
    let more = if total > rows.len() {
        rows.last().map(|row| row["id"].clone())
    } else {
        None
    };
    json!({"schema_version":1,"ok":true,"status":"ok","revision":s.revision,"result":{"pending":rows,"omitted":total-rows.len(),"after":more}})
}
pub(super) fn map(msg: String) -> &'static str {
    if msg.contains("revision mismatch") || msg.contains("publication race") {
        "stale"
    } else if msg.contains("writer busy") {
        "unavailable"
    } else {
        "invalid"
    }
}
