//! What may be given to an agent unasked. An explicit request keeps the broad
//! ranking; automatic delivery also needs words that few records use, or a
//! declared rule that a record governs what the agent touched.
use super::super::*;
use super::{citation, search, task};
use crate::knowledge_service::context::{held::Ask, rules};
mod governing;

/// Citations for `ask`, and the present form of each record in `held`.
pub(crate) fn run(root: &Path, ask: Ask<'_>, held: &[String]) -> Result<Value, String> {
    if !crate::knowledge_service::switch::on("AETHYME_KNOWLEDGE_K4", root) {
        return Err("knowledge unavailable".into());
    }
    let snapshot = {
        let _span = span("knowledge_snapshot");
        drop(store::take_timings());
        let loaded = store::load_served(root);
        crate::phase_spans::stored::catalogue();
        loaded.map_err(|_| "invalid snapshot, verify or rebuild".to_string())?
    };
    let rules = {
        let _span = span("knowledge_rules");
        rules::load(&rules::file(root))?
    };
    Ok(select(root, &snapshot, &rules, ask, held))
}

fn select(
    root: &Path,
    snapshot: &Snapshot,
    rules: &rules::Rules,
    ask: Ask<'_>,
    held: &[String],
) -> Value {
    let mut catalog = project::visible(snapshot);
    // A held record that is no longer public is simply absent here.
    let rows = held
        .iter()
        .filter_map(|id| governing::present(&catalog, id));
    let mut known = json!({"citations": rows.collect::<Vec<_>>()});
    freshness::check(root, snapshot, &mut known);
    catalog.facts.retain(|f| !rules.for_people(&f.item.path));
    let (mut output, weak) = match ask {
        Ask::Words(words) => matching(catalog, &words.chars().take(500).collect::<String>()),
        Ask::Records(ids) => {
            // A record shown earlier must not hide the next one behind the limit.
            let new = ids.iter().filter(|id| !held.contains(id));
            (governing::citations(&catalog, new), 0)
        }
    };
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

/// The best qualified records, and how many matched too weakly.
fn matching(mut catalog: Catalog, request: &str) -> (Value, usize) {
    let (ids, weak) = {
        let _span = span("knowledge_match");
        qualified(&catalog, request)
    };
    catalog.facts.retain(|f| ids.contains(&f.item.id));
    // Relevance decides here. Approval only breaks a tie, through the final
    // index order, because the shared ranking puts approval before any score.
    catalog.facts.sort_by_key(|f| !f.authoritative);
    for f in &mut catalog.facts {
        f.authoritative = false;
    }
    (search(&catalog, request, "reading-list", 3), weak)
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
