//! Records named by ID: those shown earlier, and those a declared rule says
//! govern what the agent touched. No ranking and no text match.
use super::*;

/// The fields that decide whether something shown earlier still holds.
pub(super) fn present(catalog: &Catalog, id: &str) -> Option<Value> {
    edition(catalog, id).map(row)
}

/// One citation per record still in force, approved records first.
pub(super) fn citations<'a>(catalog: &Catalog, ids: impl Iterator<Item = &'a String>) -> Value {
    let mut facts = ids
        .filter_map(|id| edition(catalog, id))
        .filter(|f| !f.item.historical)
        .collect::<Vec<_>>();
    facts.sort_by_key(|f| !f.authoritative);
    let rows = facts.into_iter().map(|f| {
        let mut row = row(f);
        row["audience"] = json!(f.item.fields.get("audience"));
        row["excerpt"] = json!(f.item.text.chars().take(400).collect::<String>());
        row
    });
    json!({"citations": rows.collect::<Vec<_>>()})
}

/// The quoted source edition, else the first one.
fn edition<'a>(catalog: &'a Catalog, id: &str) -> Option<&'a Fact> {
    let mut editions = catalog.facts.iter().filter(|f| f.item.id == id);
    let first = editions.clone().next()?;
    let source = editions.find(|f| f.item.anchor == "source");
    Some(source.unwrap_or(first))
}

fn row(f: &Fact) -> Value {
    let mut row = citation(f);
    row["editorial"] = json!(f.item.fields.get("editorial"));
    row["edition"] = json!(f.item.anchor);
    if f.item.fields.contains_key("unlocated") {
        row["start_line"] = Value::Null;
        row["end_line"] = Value::Null;
    }
    if f.item.fields.contains_key("gap") {
        row["status"] = json!("disputed");
    }
    row
}
