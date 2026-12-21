use super::*;

/// A leading PascalCase component. Preserve product and variable names
/// beginning with lowercase letters as whole search terms.
pub(super) fn prefix(token: &str) -> Option<&str> {
    if !token.as_bytes().first()?.is_ascii_uppercase() {
        return None;
    }
    let n = token
        .as_bytes()
        .windows(2)
        .position(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase())?
        + 1;
    (n >= 3).then(|| &token[..n])
}

/// One non-recursive vote from the strongest visible text match to
/// a guide that cites it. Never introduce a zero-match result or promote
/// a neighbour above the lexical winner. Exact ID priority is applied later.
pub(super) fn corroborate(c: &Catalog, scores: &mut [usize]) {
    let Some((winner, &top)) = scores
        .iter()
        .enumerate()
        .filter(|(i, _)| !c.facts[*i].item.historical)
        .max_by_key(|&(i, n)| (*n, std::cmp::Reverse(i)))
    else {
        return;
    };
    let anchor = &c.facts[winner].item.id;
    if top < 3 || anchor.is_empty() {
        return;
    }
    for (f, n) in c.facts.iter().zip(scores) {
        if *n > 0 && *n < top && !f.item.historical && f.item.references.contains(anchor) {
            *n = (*n + top / 3).min(top - 1);
        }
    }
}
