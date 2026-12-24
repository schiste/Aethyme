//! Line references in results.

use super::*;

/// The BM25F document for one scanned file. Its terms are the request
/// terms followed by the request's compounds (`loadtoken`), which only the
/// symbol field can hold: a definition named exactly like a compound is a
/// phrase match, weighted by how rare that definition is in the corpus.
///
/// `None` for a file that matches no term in any field: it only counts
/// toward the corpus size.
pub(super) fn document(
    file: &ScannedFile,
    query: &QueryTerms,
    lengths: [f64; bm25f::FIELD_COUNT],
) -> Option<Document> {
    let (name_parts, dir_parts) = path_parts(&file.path);
    let path_match = || {
        query.terms.iter().any(|term| {
            name_parts
                .iter()
                .chain(&dir_parts)
                .any(|part| part_matches(part, &term.stem))
        })
    };
    let quoted = file.phrase_tf.iter().any(|&count| count > 0);
    if file.lines.is_empty() && !quoted && !path_match() {
        return None;
    }
    let mut doc = Document::new(query.terms.len() + query.compounds.len() + query.phrases.len());
    doc.len = lengths;
    for (bit, term) in query.terms.iter().enumerate() {
        let hits = |parts: &[String]| {
            parts
                .iter()
                .filter(|part| part_matches(part, &term.stem))
                .count() as f64
        };
        doc.add(bit, Field::Name, hits(&name_parts));
        doc.add(bit, Field::Dir, hits(&dir_parts));
        doc.add(bit, Field::Code, f64::from(file.tf[bit][0]));
        doc.add(bit, Field::Comment, f64::from(file.tf[bit][1]));
    }
    for definition in &file.definitions {
        let parts = split_identifier(&definition.name);
        if parts.len() >= 2 {
            let joined = parts.concat();
            if let Some(index) = query.compounds.iter().position(|c| *c == joined) {
                doc.add(query.terms.len() + index, Field::Symbol, 1.0);
            }
        }
        for (bit, term) in query.terms.iter().enumerate() {
            let matched = parts.iter().any(|part| part_matches(part, &term.stem));
            if matched {
                doc.add(bit, Field::Symbol, 1.0);
            }
        }
    }
    let first_phrase = query.terms.len() + query.compounds.len();
    for (index, &count) in file.phrase_tf.iter().enumerate() {
        doc.add(first_phrase + index, Field::Code, f64::from(count));
    }
    Some(doc)
}

/// The length of each BM25F field of one scanned file, whether or not it
/// matches a term. Definitions are parsed only for matching files, so the
/// symbol field is empty elsewhere and its average (taken over non-empty
/// fields) stays over the files that have one.
pub(super) fn field_lengths(file: &ScannedFile) -> [f64; bm25f::FIELD_COUNT] {
    let (name_parts, dir_parts) = path_parts(&file.path);
    let mut len = [0.0; bm25f::FIELD_COUNT];
    len[Field::Name as usize] = name_parts.len() as f64;
    len[Field::Dir as usize] = dir_parts.len() as f64;
    len[Field::Symbol as usize] = file
        .definitions
        .iter()
        .map(|definition| split_identifier(&definition.name).len() as f64)
        .sum();
    len[Field::Code as usize] = f64::from(file.tokens[0]);
    len[Field::Comment as usize] = f64::from(file.tokens[1]);
    len
}
