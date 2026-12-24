//! How often recent changes touched covered and uncovered source. A change is
//! a first-parent merge, or a first-parent commit where there are no merges.
use super::*;
use crate::knowledge_service::curate::source::git;
use std::collections::{BTreeMap, BTreeSet};

/// Changes examined, stated in the report.
const LIMIT: usize = 200;

/// Every change's file list, newest first, and what a change is here.
fn changes(root: &Path) -> Option<(&'static str, Vec<Vec<String>>)> {
    let limit = format!("-n{LIMIT}");
    let base = [
        "log",
        "--first-parent",
        "--diff-merges=first-parent",
        "--no-renames",
        "--name-only",
        "-z",
        "--format=%x01",
        &limit,
    ];
    let mut unit = "merges";
    let mut log = git(root, &[&base[..], &["--merges"]].concat()).ok()?;
    if log.is_empty() {
        unit = "commits";
        log = git(root, &base).ok()?;
    }
    let changes = log
        .split(|&b| b == 1)
        .skip(1)
        .map(|change| {
            change
                .split(|&b| b == 0)
                .map(|path| path.strip_prefix(b"\n").unwrap_or(path))
                .filter(|path| !path.is_empty())
                .map(|path| String::from_utf8_lossy(path).into_owned())
                .collect()
        })
        .collect();
    Some((unit, changes))
}

/// The history summary, and uncovered directories ranked by recent changes.
pub(super) fn measure(
    root: &Path,
    source: &BTreeSet<String>,
    covered: &BTreeSet<String>,
    lines: &BTreeMap<String, usize>,
) -> (Value, Vec<Value>) {
    let _span = crate::phase_spans::span("knowledge_coverage_history");
    let read = changes(root);
    let available = read.is_some();
    let (unit, changes) = read.unwrap_or(("commits", Vec::new()));
    // Directory to (uncovered files, changes touching one, uncovered lines).
    let mut areas = BTreeMap::<&str, (usize, usize, usize)>::new();
    let area = |path: &str| path.rfind('/').unwrap_or_default();
    for path in source.difference(covered) {
        let entry = areas.entry(&path[..area(path)]).or_default();
        entry.0 += 1;
        entry.2 += lines.get(path).copied().unwrap_or_default();
    }
    let (mut touching_source, mut touching_covered) = (0, 0);
    for files in &changes {
        let mut here = BTreeSet::new();
        let (mut any, mut governed) = (false, false);
        for file in files {
            if let Some(path) = source.get(file) {
                any = true;
                if covered.contains(path) {
                    governed = true;
                } else {
                    here.insert(&path[..area(path)]);
                }
            }
        }
        touching_source += usize::from(any);
        touching_covered += usize::from(governed);
        for dir in here {
            areas.entry(dir).or_default().1 += 1;
        }
    }
    let mut ranked: Vec<_> = areas.into_iter().collect();
    ranked.sort_by(|a, b| (b.1.1, b.1.2, a.0).cmp(&(a.1.1, a.1.2, b.0)));
    let history = json!({"available":available,"unit":unit,"limit":LIMIT,"examined":changes.len(),
        "touching_source":touching_source,"touching_covered":touching_covered,
        "percent":percent(touching_covered, touching_source)});
    let areas = ranked
        .into_iter()
        .map(|(dir, (files, changes, lines))| {
            let path = if dir.is_empty() { "." } else { dir };
            json!({"path":path,"files":files,"lines":lines,"changes":changes})
        })
        .collect();
    (history, areas)
}

/// One decimal, rounded down so nearly covered never reads as covered.
pub(super) fn percent(part: usize, whole: usize) -> f64 {
    (part * 1000).checked_div(whole).unwrap_or_default() as f64 / 10.0
}
