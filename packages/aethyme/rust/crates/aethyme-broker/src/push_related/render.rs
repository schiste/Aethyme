//! Rendering the block.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn render(
    loaded: &LoadedMainGraph,
    queried: &Queried,
    changed_total: usize,
    truncated: bool,
    overlaid: usize,
    partial: Option<&str>,
    elapsed: Duration,
) -> Option<RelatedBlock> {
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
    let data_tests = tests_union_tiers[1] + tests_union_tiers[2];
    let label = main_graph::label(loaded);
    let warnings: Vec<&FileResult> = results
        .iter()
        .filter(|result| !result.still_imported_by.is_empty() || !result.still_read_by.is_empty())
        .collect();
    let have_content = !results.is_empty();
    // Nothing to say about a change the map does not cover (docs aside).
    if !have_content && unsupported.len() >= changed_total && partial.is_none() {
        return None;
    }

    let mut lines = Vec::new();
    let basis = match partial {
        Some(reason) => format!("{label}; answered from main only, {reason}"),
        None if overlaid > 0 => format!(
            "{label}; {} re-read for your HEAD",
            plural(overlaid, "file")
        ),
        None => label.clone(),
    };
    if !have_content {
        lines.push(format!(
            "  Related ({basis}): none found for {}",
            plural(changed_total, "changed file")
        ));
    } else {
        lines.push(format!("  Related ({basis}):"));
        let footer = !tests_union.is_empty();
        let warning_lines = warnings.len().min(2);
        let scope_lines = scope_wide.len().min(2);
        let mut room = MAX_LINES
            .saturating_sub(1)
            .saturating_sub(usize::from(footer))
            .saturating_sub(usize::from(data_tests > 0))
            .saturating_sub(warning_lines)
            .saturating_sub(scope_lines);
        let mut hidden = 0;
        for result in results {
            let summary = format!(
                "    {}: {}, {}, {}",
                short(&result.path),
                plural(result.tests_total.max(result.tests.len()), "test"),
                plural(
                    result.importers_total.max(result.importers.len()),
                    "importer"
                ),
                plural(result.docs.len(), "doc"),
            );
            let summary = if result.through_barrel > 0 {
                format!("{summary} (through a barrel)")
            } else {
                summary
            };
            let import_tests: Vec<String> = result
                .tests
                .iter()
                .zip(&result.test_ranks)
                .filter(|(_, rank)| **rank < 8)
                .map(|(test, _)| test.clone())
                .collect();
            let needs_tests = !import_tests.is_empty();
            let cost = 1 + usize::from(needs_tests);
            if result.tests.is_empty() && result.importers.is_empty() && result.docs.is_empty() {
                continue; // a deleted file; reported as a warning
            }
            if room < cost {
                hidden += 1;
                continue;
            }
            room -= cost;
            lines.push(summary);
            if needs_tests {
                lines.push(format!("      tests: {}", list(&import_tests, 2)));
            }
        }
        for result in warnings.iter().take(2) {
            let (verb, files) = if result.still_imported_by.is_empty() {
                ("read by", &result.still_read_by)
            } else {
                ("imported by", &result.still_imported_by)
            };
            lines.push(format!(
                "    Warning: {} is deleted but still {verb} {}: {}",
                short(result.from.as_deref().unwrap_or(&result.path)),
                plural(files.len(), "file"),
                list(files, 2),
            ));
        }
        for scope in scope_wide.iter().take(2) {
            lines.push(format!(
                "    Scope-wide: {} ({}) can affect all {} {} test(s) under {}, not listed",
                short(&scope.file),
                scope.kind.replace('_', " "),
                scope.tests_in_scope,
                scope.ecosystem,
                short(&scope.scope),
            ));
        }
        if data_tests > 0 {
            let top: Vec<String> = tests_union
                .iter()
                .zip(tests_union_reached)
                .filter(|(_, reached)| **reached != "import")
                .map(|(test, _)| test.clone())
                .collect();
            lines.push(format!(
                "  via data files: {} (top: {})",
                plural(data_tests, "test"),
                list(&top, 2)
            ));
        }
        if footer {
            let more = if hidden > 0 {
                format!("; {hidden} more changed file(s) in --json")
            } else {
                String::new()
            };
            lines.push(format!(
                "  All related tests ({tests_union_total}): aethyme graph related <path>... --json{more}"
            ));
        }
    }
    lines.truncate(MAX_LINES);

    let json = shrink_json(
        loaded,
        queried,
        changed_total,
        truncated,
        overlaid,
        partial,
        elapsed,
        &label,
    );
    Some(RelatedBlock {
        json,
        lines,
        tests: tests_union.to_vec(),
        tests_reached: tests_union_reached.clone(),
        steps: Vec::new(),
    })
}
