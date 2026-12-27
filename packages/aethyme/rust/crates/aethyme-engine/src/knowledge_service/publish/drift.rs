//! A selection names lines, and lines move. Before curating, compare each
//! existing record's catalogue text with what its range holds now, using the
//! reader's own current / moved / changed rule. A moved passage takes its new
//! lines. Anything else is left exactly as published until it is named with
//! `--refresh`, so a shifted range never quotes unrelated prose.
use super::*;
use crate::explore::knowledge::freshness::{Found, locate};
use crate::knowledge_service::curate;
use std::collections::BTreeSet;

pub(super) fn follow(
    clone: &Path,
    base: &store::Snapshot,
    head: &str,
    selection: &mut Value,
    refresh: &BTreeSet<String>,
    sources: &mut curate::source::Sources,
) -> Result<Value, Refusal> {
    let _span = crate::phase_spans::span("knowledge_publish_drift");
    let (mut moved, mut held, mut named) = (Vec::new(), Vec::new(), BTreeSet::new());
    // Many records quote one file, and reading it starts Git.
    let mut unreadable = BTreeSet::new();
    let documents = selection["documents"]
        .as_array_mut()
        .ok_or(("invalid", "The selection needs a `documents` list."))?;
    for document in documents {
        let Some(id) = document["id"].as_str().map(str::to_owned) else {
            continue;
        };
        let Some(old) = base.entries.get(&id).and_then(|entry| {
            let editions = &entry.resource.as_ref()?.editions;
            editions.iter().find(|e| e.edition == "source")
        }) else {
            continue;
        };
        if refresh.contains(&id) {
            named.insert(id);
            continue;
        }
        let path = document["path"].as_str().unwrap_or_default().to_owned();
        let first = document["first"].as_u64().unwrap_or_default() as usize;
        let last = document["last"].as_u64().unwrap_or_default() as usize;
        if !sources.contains_key(&path) && !unreadable.contains(&path) {
            match curate::blob::load(clone, head, &path).map_err(|_| limits::take()) {
                Ok(bytes) => {
                    sources.insert(path.clone(), bytes);
                }
                Err(_) => {
                    unreadable.insert(path.clone());
                }
            }
        }
        let text = sources
            .get(&path)
            .and_then(|bytes| std::str::from_utf8(bytes).ok());
        // A range of another length holds other text, wherever the old one is.
        let same_length = last + 1 == first + old.body.split('\n').count();
        let found = text.map_or(Found::Changed, |text| locate(text, &old.body, first));
        match found {
            Found::Current if same_length => {}
            Found::Moved(from, to, 1) if same_length => {
                moved.push(json!({"id":id,"path":path,"was":[first,last],"now":[from,to]}));
                document["first"] = json!(from);
                document["last"] = json!(to);
            }
            _ => {
                let now = text.map(|text| {
                    let lines = text.lines().skip(first.saturating_sub(1));
                    let taken = lines.take((last + 1).saturating_sub(first).min(80));
                    taken.collect::<Vec<_>>().join("\n")
                });
                let why = match found {
                    Found::Moved(_, _, copies) if copies > 1 => "found more than once",
                    _ => "changed",
                };
                held.push(json!({"id":id,"path":path,"lines":[first,last],"why":why,
                    "old":old.body,"new":now}));
            }
        }
    }
    if named.len() != refresh.len() {
        return Err((
            "invalid",
            "--refresh names an id that is not a published record in the selection.",
        ));
    }
    Ok(json!({"moved":moved,"needs_decision":held}))
}
