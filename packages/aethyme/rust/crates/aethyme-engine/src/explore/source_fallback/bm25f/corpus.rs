//! Corpus statistics and BM25F scoring.

use super::*;

impl Corpus {
    /// Statistics over `documents`, the files that match some term, and
    /// `lengths`, the field lengths of every searched file (the rest hold no
    /// term, but they are still part of the collection).
    ///
    /// Average lengths come from every searched file, not only the matching
    /// ones: a large file mentions more terms, so it is overrepresented among
    /// the matches, and averaging over them alone would raise the average
    /// and let hub files escape length normalization.
    pub fn new(documents: &[Document], terms: usize, lengths: &[[f64; FIELD_COUNT]]) -> Self {
        let n = lengths.len().max(documents.len()).max(1) as f64;
        let idf = (0..terms)
            .map(|term| {
                let df = documents.iter().filter(|doc| doc.contains(term)).count() as f64;
                (1.0 + (n - df + 0.5) / (df + 0.5)).ln()
            })
            .collect();
        let mut avg_len = [1.0; FIELD_COUNT];
        for (field, average) in avg_len.iter_mut().enumerate() {
            let (sum, count) = lengths
                .iter()
                .map(|len| len[field])
                .filter(|len| *len > 0.0)
                .fold((0.0, 0usize), |(sum, count), len| (sum + len, count + 1));
            if count > 0 {
                *average = (sum / count as f64).max(1.0);
            }
        }
        Corpus { idf, avg_len }
    }

    /// The weighted, length-normalized frequency of `term` across fields.
    fn pseudo_tf(&self, document: &Document, term: usize) -> f64 {
        (0..FIELD_COUNT)
            .map(|field| {
                let tf = document.tf[term][field];
                if tf <= 0.0 {
                    return 0.0;
                }
                let params = FIELDS[field];
                let norm = 1.0 - params.b + params.b * document.len[field] / self.avg_len[field];
                params.weight * tf / norm.max(f64::EPSILON)
            })
            .sum()
    }

    pub fn term_score(&self, document: &Document, term: usize) -> f64 {
        let tf = self.pseudo_tf(document, term);
        if tf <= 0.0 {
            return 0.0;
        }
        self.idf[term] * tf * (K1 + 1.0) / (tf + K1)
    }

    pub fn score(&self, document: &Document) -> f64 {
        (0..self.idf.len())
            .map(|term| self.term_score(document, term))
            .sum()
    }
}
