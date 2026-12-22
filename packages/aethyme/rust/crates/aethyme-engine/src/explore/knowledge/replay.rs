//! Operator-only replay of public search. No client route, labels, history or native scan.
use super::*;

pub(super) struct Probe {
    pub diverse: bool,
    pub candidates: Vec<Value>,
}

pub(super) fn location(f: &Fact) -> Value {
    let item = &f.item;
    let located = !item.fields.contains_key("unlocated");
    json!([
        item.path,
        located.then_some(item.start),
        located.then_some(item.end),
        item.id
    ])
}

/// The location lists belong in evaluator scratch only. Production telemetry
/// retains counts exclusively. Both arms share the same immutable snapshot.
pub fn compare(root: &Path, revision: &str, request: &str) -> Result<Value, String> {
    if std::env::var("AETHYME_KNOWLEDGE_K4").as_deref() != Ok("1") {
        return Err("knowledge unavailable".into());
    }
    if request.trim().is_empty() || request.len() > 2048 || revision.is_empty() {
        return Err("invalid replay request".into());
    }
    let snapshot = store::load(root).map_err(|_| "invalid snapshot".to_string())?;
    if snapshot.revision != revision {
        return Err("stale snapshot".into());
    }
    let catalog = project::visible(&snapshot);
    if catalog.facts.len() > 50_000 || catalog.incomplete {
        return Err("incomplete or oversized replay".into());
    }
    let arms = [false,true].map(|diverse| {
        let mut probe=Probe{diverse,candidates:vec![]};
        let result=rank::observed(&catalog,request,"search",10,Some(&mut probe));
        let shown: Vec<_> = result["citations"].as_array().into_iter().flatten().map(|row|
          json!([row["path"], row["start_line"], row["end_line"], row["id"]])).collect();
        json!({"candidates":probe.candidates,"shown":shown,"truncated":result["traversal_truncated"]})
    });
    let visible = catalog.facts.iter().map(location).collect::<Vec<_>>();
    Ok(json!({"revision":revision,"visible":visible,"control":arms[0],"experiment":arms[1]}))
}
