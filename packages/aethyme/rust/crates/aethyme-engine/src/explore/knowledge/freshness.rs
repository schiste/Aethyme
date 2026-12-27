//! Compare served passages with the file as it is now. Text that only moved
//! gets its current lines. Text that changed is withheld, never served as current.
use super::*;
use std::path::{Component, PathBuf};

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Found {
    Current,
    /// The nearest copy's lines, and how many copies the file holds.
    Moved(usize, usize, usize),
    Changed,
}

/// Only cited rows are checked, so the cost follows the answer, not the catalogue.
pub(super) fn check(root: &Path, snapshot: &Snapshot, output: &mut Value) {
    let _span = span("knowledge_source_check");
    let checkout = crate::knowledge_service::companion::checkout(root);
    let mut files = BTreeMap::new();
    for row in output["citations"].as_array_mut().into_iter().flatten() {
        let Some((path, body)) = passage(snapshot, row) else {
            continue;
        };
        let text = files
            .entry(path)
            .or_insert_with(|| read(&checkout, path).map(|t| t.replace("\r\n", "\n")));
        let first = row["start_line"].as_u64().unwrap_or(1) as usize;
        let found = text
            .as_deref()
            .map_or(Found::Changed, |text| locate(text, body, first));
        row["source_check"] = json!(match found {
            Found::Current => "current",
            Found::Moved(first, last, _) => {
                row["start_line"] = json!(first);
                row["end_line"] = json!(last);
                "moved"
            }
            Found::Changed => {
                row["summary"] = Value::Null;
                row["excerpt"] = Value::Null;
                "changed"
            }
        });
    }
}

/// The path and full text of a row that quotes a source file.
fn passage<'a>(snapshot: &'a Snapshot, row: &Value) -> Option<(&'a str, &'a str)> {
    if row["origin"] != "declared" {
        return None;
    }
    let entry = snapshot.entries.get(row["id"].as_str()?)?;
    let source = entry.node.source.as_ref()?;
    let quoted = entry.resource.as_ref()?.editions.iter();
    let edition = quoted.into_iter().find(|e| e.edition == "source")?;
    (row["edition"] == "source").then_some((source.path.as_str(), edition.body.as_str()))
}

/// A bounded regular file inside the checkout. Links are never followed.
fn read(checkout: &Path, path: &str) -> Option<String> {
    let mut file = PathBuf::from(checkout);
    for part in Path::new(path).components() {
        let Component::Normal(name) = part else {
            return None;
        };
        file.push(name);
        if file.symlink_metadata().ok()?.is_symlink() {
            return None;
        }
    }
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return None;
    }
    std::fs::read_to_string(file).ok()
}

/// Whole lines only. Repeated text resolves to the copy nearest the old place.
pub(crate) fn locate(text: &str, body: &str, first: usize) -> Found {
    let lines = text.lines().collect::<Vec<_>>();
    // Split, not `lines()`: a passage may end in blank lines, which count.
    let wanted = body.split('\n').collect::<Vec<_>>();
    if body.trim().is_empty() {
        return Found::Changed;
    }
    let copies = lines
        .windows(wanted.len())
        .enumerate()
        .filter(|(_, window)| *window == wanted)
        .map(|(index, _)| index + 1)
        .collect::<Vec<_>>();
    let nearest = copies
        .iter()
        .copied()
        .min_by_key(|line| line.abs_diff(first));
    match nearest {
        Some(line) if line == first => Found::Current,
        Some(line) => Found::Moved(line, line + wanted.len() - 1, copies.len()),
        None => Found::Changed,
    }
}

#[cfg(test)]
mod tests;
