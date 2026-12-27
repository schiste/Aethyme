//! Line references in results.

use super::*;

pub(super) fn best_symbol<'a>(
    definitions: &'a [Definition],
    query: &QueryTerms,
    idf: &[f64],
) -> Option<SymbolMatch<'a>> {
    let mut best: Option<SymbolMatch<'a>> = None;
    for definition in definitions {
        let parts = split_identifier(&definition.name);
        if parts.is_empty() {
            continue;
        }
        let joined = parts.concat();
        let mut mask = 0u32;
        let mut matched_parts = 0usize;
        for part in &parts {
            let mut hit = false;
            for (bit, term) in query.terms.iter().enumerate() {
                if part_matches(part, &term.stem) {
                    mask |= 1 << bit;
                    hit = true;
                }
            }
            matched_parts += usize::from(hit);
        }
        if mask == 0 {
            continue;
        }
        let weight = mask_weight(mask, idf);
        let part_coverage = matched_parts as f64 / parts.len() as f64;
        let exact = query.compounds.contains(&joined)
            || (parts.len() == 1 && query.terms.iter().any(|term| term.text == joined));
        let mut score = if exact && parts.len() > 1 {
            weight * 2.5 + 0.5 * parts.len() as f64
        } else if mask.count_ones() >= 2 && part_coverage >= 0.5 {
            weight * part_coverage * 1.5
        } else if exact || part_coverage >= 1.0 {
            weight * 0.6
        } else {
            0.0
        };
        if definition.kind == "variable" {
            score *= 0.5;
        }
        if score > best.as_ref().map_or(0.0, |best| best.score) {
            best = Some(SymbolMatch {
                definition,
                score,
                exact,
            });
        }
    }
    best
}

/// Best proximity window: the densest run of `WINDOW_LINES` lines by the
/// idf weight of the distinct terms it contains. Import lines are skipped:
/// a block of imports names many terms without implementing any.
pub(super) fn best_window(lines: &[MatchedLine], idf: &[f64]) -> Option<(u32, u32, u32, f64)> {
    let lines = lines.iter().filter(|line| !line.import).collect::<Vec<_>>();
    let mut best: Option<(u32, u32, u32, f64)> = None;
    for (start_index, first) in lines.iter().enumerate() {
        let mut mask = 0u32;
        let mut last = first.line;
        for line in lines[start_index..]
            .iter()
            .take_while(|line| line.line < first.line + WINDOW_LINES)
        {
            mask |= line.mask;
            last = line.line;
        }
        let bonus = if lines[start_index].definition {
            1.1
        } else {
            1.0
        };
        let score = mask_weight(mask, idf) * bonus;
        if score > best.map_or(0.0, |best| best.3) {
            best = Some((first.line, last, mask, score));
        }
    }
    best
}
