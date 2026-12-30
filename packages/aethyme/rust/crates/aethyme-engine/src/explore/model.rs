//! A small static embedding model that reorders files the text search found.
//!
//! Text search needs shared words. The model places words that are used in the
//! same way near each other, so it recognizes the right file among candidates
//! that share few words with the question. On its own it ranks worse than the
//! text search, so it never finds files, it only votes on their order.
//!
//! The vectors are `minishlab/blink-code-16M-int8` (MIT, see `model/README.md`)
//! reduced to 128 dimensions of 4 bits. A text's vector is the sum of its
//! tokens' vectors: no index, no network and no inference runtime.

use std::path::Path;

use rayon::prelude::*;

mod passages;
mod tokens;
mod vectors;
use passages::best_similarity;
use tokens::for_each_token;
use vectors::{Vector, add_token, cosine};

/// Positions in `paths`, the file closest in meaning to `text` first, each
/// similarity multiplied by the file's `weight`. Files that cannot be read
/// come last, in their given order.
pub(super) fn closest_first(
    root: &Path,
    paths: &[&str],
    text: &str,
    weight: impl Fn(&str) -> f64 + Sync,
) -> Vec<usize> {
    let mut wanted: Vector = [0; vectors::DIMENSIONS];
    for_each_token(text, |token| add_token(&mut wanted, token));
    let similarity = paths
        .par_iter()
        .map(|path| match best_similarity(root, path, &wanted) {
            // An opposite meaning is as far as an unrelated one.
            Some(similarity) => similarity.max(0.0) * weight(path),
            None => -1.0,
        })
        .collect::<Vec<_>>();
    let mut order = (0..paths.len()).collect::<Vec<_>>();
    // Stable, so equal files keep their given order.
    order.sort_by(|&a, &b| similarity[b].total_cmp(&similarity[a]));
    order
}

#[cfg(test)]
#[path = "model/tests.rs"]
mod tests;
