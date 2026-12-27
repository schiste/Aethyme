//! Line references in results.

use super::*;

/// The definitions whose name and body cover the most of the request.
///
/// A passage's coverage is the idf weight of the distinct request terms on
/// its matched lines, with terms its name matches counted twice (the name
/// says what the passage is about). An enclosing class covers everything its
/// methods do, so among passages within [`PASSAGE_NEAR_BEST`] of the best
/// coverage the shortest wins: the innermost definition that still holds
/// the request. The next passage is chosen the same way among those that do
/// not overlap one already chosen. A one-line definition (found by keyword,
/// without a parser) spans until the next definition, the end of its
/// enclosing definition, or [`PASSAGE_FALLBACK_LINES`], whichever is first.
pub(super) fn best_passages<'a>(
    file: &'a ScannedFile,
    query: &QueryTerms,
    idf: &[f64],
) -> Vec<(&'a Definition, u32)> {
    let definitions = &file.definitions;
    if definitions.is_empty() || file.lines.is_empty() {
        return Vec::new();
    }
    let mut candidates = Vec::new();
    for (index, definition) in definitions.iter().enumerate() {
        let start = definition.start_line;
        let end = if definition.end_line > start {
            definition.end_line
        } else {
            let bound = definitions
                .iter()
                .filter(|outer| outer.start_line <= start && outer.end_line > start)
                .map(|outer| outer.end_line)
                .min()
                .unwrap_or(start + PASSAGE_FALLBACK_LINES);
            definitions[index + 1..]
                .iter()
                .map(|next| next.start_line)
                .find(|&line| line > start)
                .map_or(bound, |line| line - 1)
                .min(bound)
        };
        let from = file.lines.partition_point(|line| line.line < start);
        let body = file.lines[from..]
            .iter()
            .take_while(|line| line.line <= end)
            .fold(0u32, |mask, line| mask | line.mask);
        let parts = split_identifier(&definition.name);
        let name = query
            .terms
            .iter()
            .enumerate()
            .filter(|(_, term)| parts.iter().any(|part| part_matches(part, &term.stem)))
            .fold(0u32, |mask, (bit, _)| mask | (1 << bit));
        let coverage = mask_weight(body | name, idf) + mask_weight(name, idf);
        if coverage > 0.0 {
            candidates.push((definition, start, end, coverage));
        }
    }
    let mut chosen: Vec<(&Definition, u32, u32)> = Vec::new();
    while chosen.len() < MAX_PASSAGES {
        let open = candidates
            .iter()
            .filter(|(_, start, end, _)| {
                chosen
                    .iter()
                    .all(|(_, taken_start, taken_end)| end < taken_start || start > taken_end)
            })
            .collect::<Vec<_>>();
        let Some(best) = open.iter().map(|candidate| candidate.3).reduce(f64::max) else {
            break;
        };
        let pick = open
            .iter()
            .filter(|candidate| candidate.3 >= best * PASSAGE_NEAR_BEST)
            .min_by(|a, b| {
                (a.2 - a.1)
                    .cmp(&(b.2 - b.1))
                    .then_with(|| b.3.total_cmp(&a.3))
                    .then_with(|| a.1.cmp(&b.1))
            })
            .copied();
        let Some(&(definition, start, end, _)) = pick else {
            break;
        };
        chosen.push((definition, start, end));
    }
    chosen
        .into_iter()
        .map(|(definition, _, end)| (definition, end))
        .collect()
}
