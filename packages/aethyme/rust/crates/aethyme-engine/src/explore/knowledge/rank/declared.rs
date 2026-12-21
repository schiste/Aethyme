//! Rank only the visible public editions. Document frequency never includes
//! local source, private records, or evidence that belongs to another request.
use super::*;

#[derive(Default)]
struct Matches {
    freq: [u16; 16],
    words: usize,
}

mod support;

fn count(text: &str, weight: u16, terms: &[&str], row: &mut Matches) {
    // Preserve literal identifiers. Also match a leading word such as
    // "Queue" in QueueWorker, without scoring arbitrary substrings.
    for token in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|v| !v.is_empty())
    {
        row.words += usize::from(weight == 1);
        let folded;
        let lower = if token
            .bytes()
            .all(|b| b.is_ascii() && !b.is_ascii_uppercase())
        {
            token
        } else {
            folded = token.to_lowercase();
            folded.as_str()
        };
        let stem = lexical::stem(lower);
        let prefix = support::prefix(token);
        let base = if stem.len() >= 7 {
            stem.strip_suffix("ing").or_else(|| stem.strip_suffix("ed"))
        } else {
            None
        };
        for (i, &term) in terms.iter().enumerate() {
            if term == lower || term == stem || Some(term) == base {
                row.freq[i] = row.freq[i].saturating_add(weight);
            } else if prefix.is_some_and(|p| p.eq_ignore_ascii_case(term)) {
                row.freq[i] = row.freq[i].saturating_add(1);
            }
        }
    }
}

pub(super) fn scores(c: &Catalog, terms: &[&str]) -> Vec<usize> {
    let content: Vec<_> = terms
        .iter()
        .copied()
        .filter(|t| !matches!(*t, "only" | "even" | "though"))
        .collect();
    let terms = if content.len() >= 3 {
        &content[..]
    } else {
        terms
    };
    let mut rows = Vec::new();
    let mut df = [0usize; 16];
    let mut total = 0usize;
    for (index, f) in c
        .facts
        .iter()
        .enumerate()
        .filter(|(_, f)| f.origin == "declared")
    {
        let mut row = Matches::default();
        count(&f.item.title, 3, terms, &mut row);
        count(&f.item.text, 1, terms, &mut row);
        count(&f.item.path, 1, terms, &mut row);
        for (freq, docs) in row.freq.iter().zip(&mut df) {
            *docs += usize::from(*freq > 0);
        }
        total += row.words;
        rows.push((index, row));
    }
    let n = rows.len() as f64;
    let mut out = vec![0; c.facts.len()];
    if rows.is_empty() {
        return out;
    }
    let idf = df.map(|docs| ((n + 1.) / (docs as f64 + 0.5)).ln());
    let avg = total.max(1) as f64 / n;
    for (i, row) in rows {
        // BM25 saturation and length normalization. Preserve exact identifier
        // precedence and keep ordinary text below exact titles (49) and references (50).
        let norm = 1.2 * (0.25 + 0.75 * row.words as f64 / avg);
        let mut score = 0.;
        for (&freq, weight) in row.freq.iter().zip(idf) {
            let tf = f64::from(freq);
            score += weight * tf * 2.2 / (tf + norm);
        }
        // One repeated keyword should not dominate a multi-concept question.
        if terms.len() >= 3 && row.freq.iter().filter(|&&n| n > 0).count() == 1 {
            score *= 0.75;
        }
        if score > 0. {
            out[i] = (score * 5.).round().clamp(1., 48.) as usize;
        }
    }
    if terms.len() >= 3 {
        support::corroborate(c, &mut out);
    }
    out
}

#[cfg(test)]
mod tests;
