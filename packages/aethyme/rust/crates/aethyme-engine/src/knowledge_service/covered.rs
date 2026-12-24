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
    let (mut text, mut named) = (true, Vec::new());
    for arg in &args[1..] {
        match arg.as_str() {
            "--json" => text = false,
            flag if flag.starts_with('-') => return error("invalid"),
            directory => named.push(directory),
        }
    }
    let found = std::env::current_dir().ok().and_then(|cwd| {
        let top = cwd.ancestors().find(|p| p.join(".git").exists())?;
        Some((top.to_path_buf(), cwd.strip_prefix(top).ok()?.to_path_buf()))
    });
    let Some((root, here)) = found else {
        return error("unavailable");
    };
    // Directories are given from where the command runs.
    let mut scope = Vec::new();
    for directory in named {
        let parts = here.join(directory);
        let parts = parts.components().filter(|c| c.as_os_str() != ".");
        let mut inside = Vec::new();
        for part in parts {
            match part {
                std::path::Component::Normal(name) => inside.push(name.to_string_lossy()),
                _ => return error("invalid"),
            }
        }
        scope.push(inside.join("/"));
    }
    match report(&root, &scope) {
        Ok(mut result) => {
            if text {
                result["text"] = json!(render::text(&result));
            }
            json!({"schema_version":1,"ok":true,"status":"ok","result":result})
        }
        Err("no_such_directory") => {
            let mut reply = error("invalid");
            reply["detail"] =
                json!("No tracked file is under a named directory. Check the spelling.");
            reply
        }
        Err(status) => error(status),
    }
}

fn report(root: &Path, scope: &[String]) -> Result<Value, &'static str> {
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
    let listing = files::list(root, scope)?;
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
    let (history, mut areas) = history::measure(root, &listing.source, &covered, &listing.lines);
    let lines: usize = listing.lines.values().sum();
    let covered_lines: usize = covered.iter().filter_map(|f| listing.lines.get(f)).sum();
    let records = snapshot.entries.values().filter(|e| e.resource.is_some());
    let records = records.count();
    let areas_total = areas.len();
    areas.truncate(AREAS);
    let mut result = json!({
        "reading_enabled":switch::on("AETHYME_KNOWLEDGE_K6", root),
        "catalogue":{"records":records,"records_with_paths":tied},
        "documents":documents(&served, records),
        "source_files":listing.source.len(),"covered_files":covered.len(),
        "percent":history::percent(covered.len(), listing.source.len()),
        "source_lines":lines,"covered_lines":covered_lines,
        "percent_lines":history::percent(covered_lines, lines),
        "directories":scope,
        "left_out":listing.left_out,"history":history,
        "uncovered_areas":areas,"areas_total":areas_total});
    result["next_step"] = json!(render::next_step(&result));
    Ok(result)
}

/// Documents the selection lists, else the catalogue's records, and how many
/// one `publish` takes.
fn documents(served: &Path, records: usize) -> Value {
    let file = served.join(".aethyme/knowledge/selection.json");
    let listed = std::fs::symlink_metadata(&file)
        .ok()
        .filter(|meta| meta.is_file() && meta.len() <= limits::PUBLISH_BYTES as u64)
        .and_then(|_| std::fs::read(&file).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| value["documents"].as_array().map(Vec::len));
    json!({"used":listed.unwrap_or(records),"allowed":limits::PUBLISH_DOCUMENTS})
}
