//! Checks every candidate must pass, whatever the scenario.

use std::collections::BTreeSet;
use std::path::Path;

use crate::composition_fixtures::html::Html;
use crate::composition_fixtures::tree_files;

const MARKERS: [&str; 4] = ["<<<<<<<", "=======", ">>>>>>>", "|||||||"];

/// Every candidate: no conflict markers (indented or not), and every HTML
/// file parses with unique ids.
pub(super) fn candidate_failures(dir: &Path) -> Vec<String> {
    let mut failures = Vec::new();
    for path in tree_files(dir) {
        let text = match std::fs::read_to_string(dir.join(&path)) {
            Ok(text) => text,
            Err(error) => {
                failures.push(format!("{path}: {error}"));
                continue;
            }
        };
        if text.lines().any(|line| {
            MARKERS
                .iter()
                .any(|marker| line.trim_start().starts_with(marker))
        }) {
            failures.push(format!("{path}: contains a conflict marker"));
        }
        if path.ends_with(".html") {
            match Html::parse(&text) {
                Ok(doc) => {
                    let mut seen = BTreeSet::new();
                    for node in &doc.nodes {
                        if let Some(id) = node.attr("id")
                            && !seen.insert(id.to_owned())
                        {
                            failures.push(format!("{path}: duplicate id {id:?}"));
                        }
                    }
                }
                Err(error) => failures.push(format!("{path}: does not parse: {error}")),
            }
        }
    }
    failures
}
