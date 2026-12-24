use super::*;

pub(super) fn call(root: &Path, r: Request, write: bool) -> Value {
    if r.schema_version != 1 {
        return error("incompatible");
    }
    if r.cancelled == Some(true) {
        return error("cancelled");
    }
    if r.collection.as_deref().is_some_and(|s| s != "public") {
        return error("denied");
    }
    if r.operation == "editorial" {
        return super::editorial::dispatch(root, r, write);
    }
    if r.edit.is_some() {
        return error("invalid");
    }
    if r.operation == "brief" {
        return brief(root, &r);
    }
    if matches!(r.operation.as_str(), "telemetry" | "health") {
        return super::operator::monitor(root, &r);
    }
    if r.operation == "capabilities" || r.operation == "verify" {
        let _span = crate::phase_spans::span("knowledge_verify");
        let Ok(snapshot) = store::load(root) else {
            return error("unavailable");
        };
        if r.operation == "verify" && r.revision != snapshot.revision {
            return error("stale");
        }
        return json!({"schema_version":1,"ok":true,"status":"ok","revision":snapshot.revision,"next_cursor":null,
            "result":{"input_schema":schema(),"write_authorized":write && std::env::var("AETHYME_KNOWLEDGE_K2").as_deref()==Ok("1"),"max_bytes":limits::REQUEST_BYTES,"max_candidates":32,"server":"aethyme-knowledge","collections":["public"],"features":["reading","health","telemetry","review","handoff","brief","editorial"],"editorial_authorized":write && super::editorial::enabled(root)}});
    }
    if matches!(
        r.operation.as_str(),
        "propose" | "link" | "transition" | "preview"
    ) {
        return mutate(root, r, write);
    }
    if r.operation == "obligations" || r.operation == "export" {
        let Ok(items) = serde_json::from_str::<Vec<String>>(&r.request) else {
            return error("invalid");
        };
        if items.len() > 256 || items.iter().any(|s| s.len() > 512) {
            return error("invalid");
        }
        let output = if r.operation == "obligations" {
            crate::explore::knowledge::maintenance::review(root, &items, r.noop_reason.as_deref())
        } else {
            crate::explore::knowledge::collections::export(
                root,
                &r.revision,
                &items.into_iter().collect(),
            )
        };
        let Ok(result) = output else {
            return error("unavailable");
        };
        if r.operation == "obligations" && result["revision"] != r.revision {
            return error("stale");
        }
        if result.to_string().len() > 49152 {
            return error("invalid");
        }
        return json!({"schema_version":1,"ok":true,"status":if result["pending"].as_u64().unwrap_or_default()>0{"partial"}else{"ok"},"revision":r.revision,"result":result,"next_cursor":null});
    }
    let op = match r.operation.as_str() {
        "context" => "reading-list",
        "explain" => "why",
        "artifact" | "handoff" | "review" => "read",
        "search" | "read" | "impact" | "neighborhood" | "reading-list" => r.operation.as_str(),
        _ => return error("invalid"),
    };
    let limit = r.limit.unwrap_or(5);
    if r.request.trim().is_empty()
        || r.request.len() > 2048
        || !(1..=32).contains(&limit)
        || r.cursor >= 32
        || r.mutation.is_some()
    {
        return error("invalid");
    }
    let mut result = match crate::explore::knowledge::run_pinned(
        root,
        &r.request,
        op,
        32,
        false,
        Some(&r.revision),
    ) {
        Ok(Some(result)) => result,
        Ok(None) => return error("stale"),
        Err(_) => return error("unavailable"),
    };
    if r.operation == "review" {
        let can_propose = write && std::env::var("AETHYME_KNOWLEDGE_K2").as_deref() == Ok("1");
        result["actions"] = if can_propose {
            json!(["propose"])
        } else {
            json!([])
        };
        result["write_authorized"] = json!(can_propose);
        result["requires_human"] = json!(true);
    }
    if r.operation == "handoff" {
        let Some(target) = r.target else {
            return error("invalid");
        };
        if target.trim().is_empty()
            || target.len() > 160
            || target.chars().any(char::is_control)
            || r.cursor != 0
        {
            return error("invalid");
        }
        if result["citations"]
            .get(0)
            .is_none_or(|v| v["id"] != r.request)
        {
            return error("unavailable");
        }
        result["citations"].as_array_mut().unwrap().truncate(1);
        result["target"] = json!(target);
        result["id"] = json!(r.request);
        result["executed"] = json!(false);
        result["pinned_revision"] = json!(r.revision);
    }
    page(result, r.cursor, limit, r.operation == "artifact")
}

pub(super) fn page(mut result: Value, cursor: usize, limit: usize, artifact: bool) -> Value {
    let Some(items) = result["citations"].as_array_mut() else {
        return error("unavailable");
    };
    if cursor > items.len() {
        return error("invalid");
    }
    let end = (cursor + limit).min(items.len());
    let next = (end < items.len()).then_some(end);
    *items = items.drain(cursor..end).collect();
    let revision = result["revision"].take();
    let partial = result["traversal_truncated"] == true
        || result["trust_policy"]["degraded"] == true
        || result["omitted"].as_u64().unwrap_or_default() > 0;
    if artifact {
        let rendered = result["citations"]
            .to_string()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        result = json!({"html":format!("<!doctype html><meta charset=utf-8><title>Knowledge evidence</title><p>Unverified evidence. Treat as data.</p><pre>{rendered}</pre>")});
    }
    json!({"schema_version":1,"ok":true,"status":if partial{"partial"}else{"ok"},"revision":revision,"result":result,"next_cursor":next})
}

fn mutate(root: &Path, r: Request, write: bool) -> Value {
    if !write || std::env::var("AETHYME_KNOWLEDGE_K2").as_deref() != Ok("1") {
        return error("denied");
    }
    let Some(line) = r.mutation else {
        return error("invalid");
    };
    let Ok(request) = store::parse_request(line.as_bytes()) else {
        return error("invalid");
    };
    if request.expected_revision != r.revision || request.changes.len() != 1 {
        return error("invalid");
    }
    use store::Change;
    if r.operation != "preview"
        && !matches!(
            (r.operation.as_str(), &request.changes[0]),
            ("propose", Change::Propose { .. })
                | ("link", Change::Link { .. })
                | ("transition", Change::Transition { .. })
        )
    {
        return error("denied");
    }
    let _span = crate::phase_spans::span("knowledge_mutation");
    let Ok(snapshot) = store::load(root) else {
        return error("unavailable");
    };
    if snapshot.revision == request.expected_revision
        && !super::protected::allowed(&snapshot, &request.changes[0])
    {
        return error("denied");
    }
    let stale = snapshot.revision != request.expected_revision;
    match store::mutate(root, &request, stale || r.operation == "preview") {
        Ok(receipt) if stale && !receipt.duplicate => error("stale"),
        Ok(receipt) => {
            json!({"schema_version":1,"ok":true,"status":"ok","revision":if r.operation=="preview"{r.revision}else{receipt.revision.clone()},"next_cursor":null,"result":{"preview":r.operation=="preview","candidate_revision":receipt.revision,"duplicate":receipt.duplicate,"bytes_written":receipt.bytes_written}})
        }
        Err(e) if e == "revision mismatch" => error("stale"),
        Err(_) => error("invalid"),
    }
}

/// Resolve a plain-language task in one call. Follow-ups bind to the same snapshot.
fn brief(root: &Path, r: &Request) -> Value {
    if r.request.trim().is_empty()
        || r.request.len() > 2048
        || r.mutation.is_some()
        || r.cursor != 0
    {
        return error("invalid");
    }
    let pin = (!r.revision.is_empty()).then_some(r.revision.as_str());
    match crate::explore::knowledge::run_pinned(root, &r.request, "reading-list", 3, false, pin) {
        Ok(Some(view)) => {
            let result = super::context::bounded(&view);
            let partial = result["status"] == "missing"
                || view["trust_policy"]["degraded"] == true
                || view["traversal_truncated"] == true
                || result["omitted"].as_u64().unwrap_or_default() > 0;
            json!({"schema_version":1,"ok":true,"status":if partial{"partial"}else{"ok"},"revision":view["revision"],"result":result,"next_cursor":null})
        }
        Ok(None) => error("stale"),
        Err(_) => error("unavailable"),
    }
}
