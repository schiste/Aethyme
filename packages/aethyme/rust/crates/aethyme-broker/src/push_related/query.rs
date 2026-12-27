//! Querying the graph.

use super::*;

/// Related files of every changed file. Returns the per-file results (those
/// with something to say, heaviest first), unsupported changed paths, whether
/// every changed file was examined, and the union of related tests.
pub(super) fn query(
    current: &ImportMap,
    changed: &[(String, Change)],
    old_importers: &HashMap<String, Vec<(String, bool)>>,
    exact: bool,
) -> Queried {
    let in_diff: HashSet<&str> = changed
        .iter()
        .flat_map(|(path, change)| {
            let old = match change {
                Change::Renamed { from } => Some(from.as_str()),
                _ => None,
            };
            std::iter::once(path.as_str()).chain(old)
        })
        .collect();
    let current_query = current.query();

    let mut results = Vec::new();
    let mut unsupported = Vec::new();
    // Best (tier rank, place within that tier of the file's own list) per test.
    let mut tests_union: BTreeMap<String, (u8, usize)> = BTreeMap::new();
    let mut scope_wide: Vec<ScopeWide> = Vec::new();
    let examined_all = changed.len() <= MAX_EXAMINED;
    for (path, change) in changed.iter().take(MAX_EXAMINED) {
        let mut result = FileResult {
            path: path.clone(),
            ..FileResult::default()
        };
        match change {
            Change::Deleted => {
                result.change = Some("deleted");
                result.still_imported_by =
                    still_importers(old_importers, current, path, &in_diff, exact, false);
                result.still_read_by =
                    still_importers(old_importers, current, path, &in_diff, exact, true);
            }
            other => {
                result.change = Some(match other {
                    Change::Added => "added",
                    Change::Renamed { .. } => "renamed",
                    _ => "modified",
                });
                if let Change::Renamed { from } = other {
                    result.from = Some(from.clone());
                    result.still_imported_by =
                        still_importers(old_importers, current, from, &in_diff, exact, false);
                    result.still_read_by =
                        still_importers(old_importers, current, from, &in_diff, exact, true);
                }
                let related = current_query.related(path);
                if !related.known {
                    unsupported.push(path.clone());
                    continue;
                }
                let has_edges = !(related.importers.is_empty() && related.tests.is_empty());
                let supported = has_edges
                    || related.scope_wide.is_some()
                    || current
                        .file_index(path)
                        .map(|index| &current.files[index])
                        .is_some_and(|file| {
                            file.lang != Lang::Unparsed
                                || matches!(
                                    file.class,
                                    FileClass::Doc | FileClass::Test | FileClass::Config
                                )
                        });
                if !supported {
                    unsupported.push(path.clone());
                    continue;
                }
                result.through_barrel = related
                    .importers
                    .iter()
                    .chain(&related.tests)
                    .filter(|hit| hit.reason == "barrel")
                    .count();
                result.importers_total = related.importers_total;
                result.tests_total = related.tests_total;
                result.importers = related.importers.into_iter().map(|hit| hit.path).collect();
                for hit in related.tests {
                    if in_diff.contains(hit.path.as_str()) {
                        result.tests_in_diff.push(hit.path.clone());
                    }
                    result
                        .test_ranks
                        .push(reached_rank(&hit.reached) * 8 + reason_rank(&hit.reason));
                    result.tests.push(hit.path);
                }
                result.docs = related.docs.into_iter().map(|hit| hit.path).collect();
                if let Some(scope) = related.scope_wide {
                    scope_wide.push(scope.clone());
                    result.scope_wide = Some(scope);
                }
            }
        }
        // Each file's list is already nearest first, so a test's place in its
        // tier says how strongly that file points at it. Ordering the union by
        // place interleaves the files instead of listing them by path.
        let mut placed: HashMap<u8, usize> = HashMap::new();
        for (test, rank) in result.tests.iter().zip(&result.test_ranks) {
            let place = placed.entry(*rank).or_insert(0);
            let best = tests_union.entry(test.clone()).or_insert((*rank, *place));
            *best = (*best).min((*rank, *place));
            *place += 1;
        }
        if result.has_content() {
            results.push(result);
        }
    }
    results.sort_by(|a, b| b.weight().cmp(&a.weight()).then(a.path.cmp(&b.path)));
    let tests_union_total = tests_union.len();
    let mut tests_union_tiers = [0_usize; 3];
    for (rank, _) in tests_union.values() {
        tests_union_tiers[usize::from(*rank / 8).min(2)] += 1;
    }
    let mut ranked: Vec<(u8, usize, String)> = tests_union
        .into_iter()
        .map(|(path, (rank, place))| (rank, place, path))
        .collect();
    ranked.sort();
    ranked.truncate(MAX_RELATED_PER_LIST);
    Queried {
        results,
        unsupported,
        examined_all,
        tests_union_reached: ranked.iter().map(|(rank, _, _)| tier_name(*rank)).collect(),
        tests_union: ranked.into_iter().map(|(_, _, path)| path).collect(),
        tests_union_tiers,
        tests_union_total,
        scope_wide,
    }
}
