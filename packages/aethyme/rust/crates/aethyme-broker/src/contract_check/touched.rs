//! Which symbols a diff touches.

use super::*;

/// Find tracked symbols whose occurrences are reduced by a diff.
///
/// Input from production callers is Git unified-diff output: each raw
/// `diff --git` header starts a filepair. Headerless helper input is treated as
/// one implicit filepair.
pub fn find_touched_symbols(
    diff_lines: &[String],
    tracked: &BTreeSet<String>,
) -> Result<BTreeMap<String, Vec<String>>, String> {
    find_touched_symbols_with_limit(diff_lines, tracked, MAX_SYMBOL_SET_SIZE_BYTES)
}

pub(super) fn find_touched_symbols_with_limit(
    diff_lines: &[String],
    tracked: &BTreeSet<String>,
    matcher_size_limit: usize,
) -> Result<BTreeMap<String, Vec<String>>, String> {
    let matcher = build_symbol_matcher(tracked, matcher_size_limit)?;
    if matcher.symbols.is_empty() {
        return Ok(BTreeMap::new());
    }

    Ok(find_touched_symbols_by_filepair(
        diff_lines,
        &matcher.symbols,
        |body, visit_match| {
            for (id, symbol) in matcher.symbols.iter().enumerate() {
                for _ in 0..literal_symbol_match_count(body, symbol, &matcher.fallbacks[id]) {
                    visit_match(id);
                }
            }
        },
    ))
}

pub(super) fn find_touched_symbols_by_filepair(
    diff_lines: &[String],
    symbols: &[&str],
    mut match_line: impl FnMut(&str, &mut dyn FnMut(usize)),
) -> BTreeMap<String, Vec<String>> {
    let mut findings = BTreeMap::<String, Vec<String>>::new();
    visit_diff_filepairs(diff_lines, |filepair| {
        // First find out whether this filepair removes any content. This pass
        // only checks diff prefixes; addition-only files never invoke the
        // symbol matcher, even when they contain many generated lines.
        let has_removals = visit_changed_lines(filepair, |_, _, _| {});
        if !has_removals {
            return;
        }

        let mut removed = vec![Vec::new(); symbols.len()];
        let mut removed_counts = vec![0usize; symbols.len()];
        let mut added = vec![0usize; symbols.len()];
        let mut seen_on_line = vec![false; symbols.len()];
        visit_changed_lines(filepair, |is_removal, line, body| {
            if is_removal {
                seen_on_line.fill(false);
                let mut record_match = |id: usize| {
                    removed_counts[id] += 1;
                    if !seen_on_line[id] {
                        removed[id].push(line.clone());
                        seen_on_line[id] = true;
                    }
                };
                match_line(body, &mut record_match);
            } else {
                let mut record_match = |id: usize| added[id] += 1;
                match_line(body, &mut record_match);
            }
        });

        for (((symbol, removed_lines), removed_count), added_count) in symbols
            .iter()
            .copied()
            .zip(removed)
            .zip(removed_counts)
            .zip(added)
        {
            if removed_count > added_count {
                findings
                    .entry(symbol.to_string())
                    .or_default()
                    .extend(removed_lines);
            }
        }
    });
    findings
}
