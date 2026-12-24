//! `aethyme knowledge coverage`: which tracked source files a record governs.
//! Read only, and it needs no switch: it is how a repository without knowledge
//! finds where to start.
use super::*;
mod files;
mod history;
mod render;
#[cfg(test)]
mod tests;

/// Areas listed. The total is always reported beside them.
const AREAS: usize = 15;

pub(super) fn command(args: &[String]) -> Value {
    let text = match &args[1..] {
        [] => true,
        [flag] if flag == "--json" => false,
        _ => return error("invalid"),
    };
    let Some(root) = std::env::current_dir().ok().and_then(|cwd| {
        let top = cwd.ancestors().find(|p| p.join(".git").exists());
        top.map(Path::to_path_buf)
    }) else {
        return error("unavailable");
    };
    match report(&root) {
        Ok(mut result) => {
            if text {
                result["text"] = json!(render::text(&result));
            }
            json!({"schema_version":1,"ok":true,"status":"ok","result":result})
        }
        Err(status) => error(status),
    }
}

fn report(root: &Path) -> Result<Value, &'static str> {
    let _span = crate::phase_spans::span("knowledge_coverage");
    let served = companion::select(root).unwrap_or_else(|| root.to_path_buf());
    let snapshot = store::load(&served).map_err(|_| "unavailable")?;
    let rules = context::rules::load(&context::rules::file(root)).map_err(|_| "invalid")?;
    // A rule for a record the catalogue does not have covers nothing.
    let paths: Vec<&str> = rules
        .governs
        .iter()
        .filter(|(id, scope)| snapshot.entries.contains_key(*id) && !scope.paths.is_empty())
        .flat_map(|(_, scope)| scope.paths.iter().map(String::as_str))
        .collect();
    let tied = rules
        .governs
        .iter()
        .filter(|(id, scope)| snapshot.entries.contains_key(*id) && !scope.paths.is_empty())
        .count();
    let listing = files::list(root)?;
    let covered: std::collections::BTreeSet<String> = listing
        .source
        .iter()
        .filter(|file| {
            paths.iter().any(|rule| {
                file.as_str() == *rule || rule.ends_with('/') && file.starts_with(*rule)
            })
        })
        .cloned()
        .collect();
    let (history, mut areas) = history::measure(root, &listing.source, &covered);
    let records = snapshot.entries.values().filter(|e| e.resource.is_some());
    let areas_total = areas.len();
    areas.truncate(AREAS);
    let mut result = json!({
        "reading_enabled":switch::on("AETHYME_KNOWLEDGE_K6", root),
        "catalogue":{"records":records.count(),"records_with_paths":tied},
        "source_files":listing.source.len(),"covered_files":covered.len(),
        "percent":history::percent(covered.len(), listing.source.len()),
        "left_out":listing.left_out,"history":history,
        "uncovered_areas":areas,"areas_total":areas_total});
    result["next_step"] = json!(render::next_step(&result));
    Ok(result)
}
