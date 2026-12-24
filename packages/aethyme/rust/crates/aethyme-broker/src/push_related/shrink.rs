//! Shrinking the JSON to its limit.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn shrink_json(
    loaded: &LoadedMainGraph,
    queried: &Queried,
    changed_total: usize,
    truncated: bool,
    overlaid: usize,
    partial: Option<&str>,
    elapsed: Duration,
    label: &str,
) -> serde_json::Value {
    let Queried {
        results,
        unsupported,
        tests_union,
        tests_union_reached,
        tests_union_tiers,
        tests_union_total,
        scope_wide,
        ..
    } = queried;
    let build = |per_list: usize, files: usize, tests: usize, cut: bool| {
        let path_list = |paths: &[String]| json!({"count": paths.len(), "paths": paths.iter().take(per_list).collect::<Vec<_>>()});
        let changed: Vec<serde_json::Value> = results
            .iter()
            .take(files)
            .map(|result| {
                let mut entry = serde_json::Map::new();
                entry.insert("path".into(), result.path.clone().into());
                entry.insert("change".into(), result.change.unwrap_or("modified").into());
                if let Some(from) = &result.from {
                    entry.insert("from".into(), from.clone().into());
                }
                if !result.still_read_by.is_empty() {
                    entry.insert("still_read_by".into(), path_list(&result.still_read_by));
                }
                if !result.still_imported_by.is_empty() {
                    entry.insert(
                        "still_imported_by".into(),
                        path_list(&result.still_imported_by),
                    );
                }
                if let Some(scope) = &result.scope_wide {
                    entry.insert("scope_wide".into(), json!(scope));
                }
                if result.change != Some("deleted") {
                    let mut importers = path_list(&result.importers);
                    importers["count"] = json!(result.importers_total.max(result.importers.len()));
                    entry.insert("importers".into(), importers);
                    let mut tests = path_list(&result.tests);
                    tests["count"] = json!(result.tests_total.max(result.tests.len()));
                    tests["reached"] = json!(
                        result
                            .test_ranks
                            .iter()
                            .take(per_list)
                            .map(|rank| tier_name(*rank))
                            .collect::<Vec<_>>()
                    );
                    tests["in_diff"] = json!(
                        result
                            .tests_in_diff
                            .iter()
                            .take(per_list)
                            .collect::<Vec<_>>()
                    );
                    entry.insert("tests".into(), tests);
                    entry.insert("docs".into(), path_list(&result.docs));
                }
                serde_json::Value::Object(entry)
            })
            .collect();
        let mut union = path_list_n(tests_union, tests);
        union["count"] = json!(tests_union_total);
        union["reached"] = json!(tests_union_reached.iter().take(tests).collect::<Vec<_>>());
        union["by_reach"] = json!({
            "import": tests_union_tiers[0],
            "data": tests_union_tiers[1],
            "data_2hop": tests_union_tiers[2],
        });
        union["capped"] = json!(*tests_union_total > MAX_RELATED_PER_LIST);
        json!({
            "source": "main_import_map",
            "status": if partial.is_some() { "partial" } else { "complete" },
            "label": label,
            "graph_commit": loaded.graph.meta.commit,
            "commits_behind_default": loaded.commits_behind,
            "overlay_files": overlaid,
            "changed_files": changed_total,
            "changed": changed,
            "tests_union": union,
            "scope_wide": scope_wide.iter().take(per_list.max(2)).collect::<Vec<_>>(),
            "unsupported_changed": {
                "count": unsupported.len(),
                "paths": unsupported.iter().take(UNSUPPORTED_LISTED.min(per_list.max(1))).collect::<Vec<_>>(),
            },
            "truncated": cut || truncated || files < results.len(),
            "limits": {
                "changed": MAX_CHANGED,
                "paths_per_list": PATHS_PER_LIST,
                "tests_union": TESTS_UNION,
                "tests_per_list": MAX_RELATED_PER_LIST,
                "overlay_files": OVERLAY_CAP,
            },
            "elapsed_ms": elapsed.as_millis() as u64,
            "reason": partial,
        })
    };
    let mut files = MAX_CHANGED;
    let mut per_list = PATHS_PER_LIST;
    let mut tests = TESTS_UNION;
    loop {
        let value = build(per_list, files, tests, false);
        let size = serde_json::to_vec(&value).map_or(usize::MAX, |bytes| bytes.len());
        if size <= MAX_JSON_BYTES {
            return value;
        }
        if per_list > 2 {
            per_list = (per_list / 2).max(2);
        } else if files > 1 {
            files = (files / 2).max(1);
            tests = tests.min(10);
        } else if tests > 0 || per_list > 0 {
            per_list = 0;
            tests = 0;
        } else {
            let value = build(0, 0, 0, true);
            let size = serde_json::to_vec(&value).map_or(usize::MAX, |bytes| bytes.len());
            if size <= MAX_JSON_BYTES {
                return value;
            }
            // A single oversized unsupported path or reason: drop the free text.
            return json!({
                "source": "main_import_map",
                "status": if partial.is_some() { "partial" } else { "complete" },
                "label": label,
                "changed_files": changed_total,
                "truncated": true,
            });
        }
    }
}

fn path_list_n(paths: &[String], shown: usize) -> serde_json::Value {
    json!({"count": paths.len(), "paths": paths.iter().take(shown).collect::<Vec<_>>()})
}
