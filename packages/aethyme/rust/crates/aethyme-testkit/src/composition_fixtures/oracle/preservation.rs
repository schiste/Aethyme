//! Nothing outside the allowed contributions may move.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::composition_fixtures::html::Html;
use crate::composition_fixtures::{CaseInput, tree_files};

/// Nothing outside the allowed contributions' changes may move:
///
/// * the candidate's file set is the baseline's, plus files the allowed
///   contributions add, minus files they delete;
/// * a file no allowed contribution changes is byte-identical to the
///   baseline's;
/// * in an HTML file, every baseline element with an id that no allowed
///   contribution changes (tag, attributes, or descendant text) is present
///   with the same tag, attributes and descendant text.
pub(super) fn preservation_failures(
    case: &CaseInput,
    scenario: &str,
    allowed: &[String],
    dir: &Path,
) -> Vec<String> {
    let baseline = case.tree_dir(&case.scenario(scenario).baseline);
    let pairs: Vec<(PathBuf, PathBuf)> = allowed
        .iter()
        .map(|id| (case.base_dir(id), case.result_dir(id)))
        .collect();
    let read = |dir: &Path, path: &str| std::fs::read(dir.join(path)).ok();
    let mut expected: BTreeSet<String> = tree_files(&baseline).into_iter().collect();
    for (base, result) in &pairs {
        let (before, after): (BTreeSet<String>, BTreeSet<String>) = (
            tree_files(base).into_iter().collect(),
            tree_files(result).into_iter().collect(),
        );
        expected.extend(after.difference(&before).cloned());
        for deleted in before.difference(&after) {
            expected.remove(deleted);
        }
    }
    let actual: BTreeSet<String> = tree_files(dir).into_iter().collect();
    let mut failures = Vec::new();
    for missing in expected.difference(&actual) {
        failures.push(format!("{missing}: missing from the candidate"));
    }
    for extra in actual.difference(&expected) {
        failures.push(format!("{extra}: no allowed contribution adds it"));
    }
    for path in tree_files(&baseline) {
        let Some(candidate) = read(dir, &path) else {
            continue;
        };
        let changers: Vec<&(PathBuf, PathBuf)> = pairs
            .iter()
            .filter(|(base, result)| read(base, &path) != read(result, &path))
            .collect();
        let original = read(&baseline, &path).expect("baseline file");
        if changers.is_empty() {
            if candidate != original {
                failures.push(format!(
                    "{path}: no allowed contribution changes it, but the candidate does"
                ));
            }
            continue;
        }
        if !path.ends_with(".html") {
            continue;
        }
        let parse = |bytes: &[u8]| {
            Html::parse(&String::from_utf8_lossy(bytes))
                .ok()
                .map(|doc| signatures(&doc))
        };
        let (Some(before), Some(after)) = (parse(&original), parse(&candidate)) else {
            continue; // a parse failure is already reported
        };
        let touched = |id: &str| {
            changers.iter().any(|(base, result)| {
                let side = |dir: &Path| {
                    read(dir, &path)
                        .and_then(|bytes| parse(&bytes))
                        .and_then(|sigs| sigs.get(id).cloned())
                };
                side(base) != side(result)
            })
        };
        for (id, signature) in &before {
            if touched(id) {
                continue;
            }
            match after.get(id) {
                None => failures.push(format!(
                    "{path}: #{id} was dropped, though no allowed contribution changes it"
                )),
                Some(now) if now != signature => failures.push(format!(
                    "{path}: #{id} changed, though no allowed contribution changes it"
                )),
                Some(_) => {}
            }
        }
    }
    failures
}

/// Element id → its tag, sorted attributes and descendant text.
fn signatures(doc: &Html) -> BTreeMap<String, String> {
    (1..doc.nodes.len())
        .filter_map(|index| {
            let node = &doc.nodes[index];
            let id = node.attr("id")?;
            let mut attrs = node.attrs.clone();
            attrs.sort();
            Some((
                id.to_owned(),
                format!("{}{attrs:?}|{}", node.tag, doc.text(index)),
            ))
        })
        .collect()
}
