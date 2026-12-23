//! What may be added to a prompt unasked. An explicit request keeps the broad
//! ranking; automatic delivery also needs words that few records use.
use super::super::*;
use super::{citation, search, task};

/// Citations for `request`, and the present form of each record in `held`.
pub(crate) fn run(root: &Path, request: &str, held: &[String]) -> Result<Value, String> {
    if !crate::knowledge_service::switch::on("AETHYME_KNOWLEDGE_K4", root) {
        return Err("knowledge unavailable".into());
    }
    let snapshot = {
        let _span = span("knowledge_snapshot");
        store::load(root).map_err(|_| "invalid snapshot, verify or rebuild".to_string())?
    };
    Ok(select(root, &snapshot, request, held))
}

fn select(root: &Path, snapshot: &Snapshot, request: &str, held: &[String]) -> Value {
    let mut catalog = project::visible(snapshot);
    // A held record that is no longer public is simply absent here.
    let rows = held.iter().filter_map(|id| present(&catalog, id));
    let mut known = json!({"citations": rows.collect::<Vec<_>>()});
    freshness::check(root, snapshot, &mut known);
    let (ids, weak) = qualified(&catalog, request);
    catalog.facts.retain(|f| ids.contains(&f.item.id));
    // Relevance decides here. Approval only breaks a tie, through the final
    // index order, because the shared ranking puts approval before any score.
    catalog.facts.sort_by_key(|f| !f.authoritative);
    for f in &mut catalog.facts {
        f.authoritative = false;
    }
    let mut output = search(&catalog, request, "reading-list", 3);
    freshness::check(root, snapshot, &mut output);
    output["revision"] = json!(snapshot.revision);
    output["weak_dropped"] = json!(weak);
    output["held"] = known["citations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row["id"].as_str()?.to_owned(), row.clone())))
        .collect::<serde_json::Map<_, _>>()
        .into();
    output
}

/// The fields that decide whether something shown earlier still holds.
fn present(catalog: &Catalog, id: &str) -> Option<Value> {
    let mut editions = catalog.facts.iter().filter(|f| f.item.id == id);
    let first = editions.clone().next()?;
    let f = editions
        .find(|f| f.item.anchor == "source")
        .unwrap_or(first);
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
    Some(row)
}

/// A record qualifies when the request names its identifier or path, shares two
/// words with its subject (title and identifier name), shares two words that
/// few records use with one of them in the subject, or any three such words.
/// Also count the records that only the broad ranking would have accepted.
fn qualified(catalog: &Catalog, request: &str) -> (BTreeSet<String>, usize) {
    let q = request.trim().to_lowercase();
    let terms = lexical::terms(&q);
    let named = q
        .split(|c: char| c.is_whitespace() || c == ':')
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        // A plain word is not a name, even when a record happens to have it.
        .filter(|w| w.contains(['_', '/', '.']))
        .collect::<BTreeSet<_>>();
    // Per record: words anywhere, words in its subject, named, broad match.
    let mut records = BTreeMap::<&str, (u16, u16, bool, bool)>::new();
    for f in &catalog.facts {
        let item = &f.item;
        // An identifier is `kind_name_suffix`; only the name says what it is.
        let name = item.id.split('_').nth(1).unwrap_or(&item.id);
        let subject = format!("{} {name}", item.title).to_lowercase();
        let rest = format!("{} {}", item.path, item.text).to_lowercase();
        let record = records.entry(&item.id).or_default();
        record.0 |= task::hits(&subject, &terms) | task::hits(&rest, &terms);
        record.1 |= task::hits(&subject, &terms);
        record.2 |= named.contains(item.id.to_lowercase().as_str())
            || named.contains(item.path.to_lowercase().as_str());
        record.3 |= task::score(item, &q, &terms) > 0;
    }
    let common = (records.len() / 8).max(2);
    let rare = (0..terms.len())
        .map(|i| 1u16 << i)
        .filter(|&bit| records.values().filter(|r| r.0 & bit != 0).count() <= common)
        .fold(0, |mask, bit| mask | bit);
    let mut ids = BTreeSet::new();
    let mut weak = 0;
    for (id, (anywhere, subject, named, broad)) in records {
        let shared = (anywhere & rare).count_ones();
        let about = subject.count_ones() >= 2 || shared == 2 && subject & rare != 0;
        if named || about || shared >= 3 {
            ids.insert(id.to_owned());
        } else {
            weak += usize::from(broad);
        }
    }
    (ids, weak)
}

#[cfg(test)]
mod tests;
