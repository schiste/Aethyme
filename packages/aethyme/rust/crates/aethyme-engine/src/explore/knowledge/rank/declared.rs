//! Rank only the visible public editions. Document frequency never includes
//! local source, private records, or evidence that belongs to another request.
use super::*;

#[derive(Default)]
struct Matches {
    freq: [u16; 16],
    words: usize,
}

fn count(text: &str, weight: u16, terms: &[&str], row: &mut Matches) {
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|v| !v.is_empty())
    {
        if weight == 1 {
            row.words += 1;
        }
        let stem = lexical::stem(word);
        if let Some(i) = terms.iter().position(|t| *t == word || *t == stem) {
            row.freq[i] = row.freq[i].saturating_add(weight);
        }
    }
}

pub(super) fn scores(c: &Catalog, terms: &[&str]) -> Vec<usize> {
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
        count(&f.item.title.to_lowercase(), 3, terms, &mut row);
        count(&f.item.text.to_lowercase(), 1, terms, &mut row);
        count(&f.item.path.to_lowercase(), 1, terms, &mut row);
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
        // precedence and keep ordinary text below explicit references.
        let norm = 1.2 * (0.25 + 0.75 * row.words as f64 / avg);
        let mut score = 0.;
        for (&freq, weight) in row.freq.iter().zip(idf) {
            let tf = f64::from(freq);
            score += weight * tf * 2.2 / (tf + norm);
        }
        if score > 0. {
            out[i] = (score * 5.).round().clamp(1., 49.) as usize;
        }
    }
    out
}

#[cfg(test)]
mod tests;
