//! One ranking from several: the question's search, the guessed words' search
//! and the order the embedding model gives their files.

use super::super::model;
use super::*;

/// Added to a rank before it is inverted, so that the second and third places
/// of a list still count beside its first.
const RANK_OFFSET: usize = 11;

/// What one place in a list is worth. Scores of different searches are not
/// comparable, ranks are.
fn vote(rank: usize) -> f64 {
    1.0 / (RANK_OFFSET + rank) as f64
}

struct Candidate {
    votes: f64,
    /// The best rank a text search gave the file; its hint comes from there.
    rank: usize,
    hint: AnswerItem,
}

/// Merge rankings by reciprocal rank: a file is worth the sum of its votes,
/// so one that several lists rank high comes before one that a single list
/// found. The model orders the files the searches found, with a third of the
/// votes. Every ranking describes its first [`LISTED_FILES`] files; the
/// question's comes first. The model does not know tests or vendored copies
/// from source, so `wants` weighs its order as it does the searches'.
pub(super) fn fuse(
    root: &Path,
    (text, wants): (&str, RoleWants),
    rankings: Vec<Ranked>,
    max_hits: usize,
    deadline: Instant,
) -> Ranked {
    let searches = rankings.len() as f64;
    let mut fused = Ranked::default();
    let mut found: Vec<Candidate> = Vec::new();
    let mut at = HashMap::new();
    for (list, ranked) in rankings.into_iter().enumerate() {
        if list == 0 {
            fused.signals = ranked.signals;
            fused.documents = ranked.documents;
        }
        for (rank, hint) in ranked.hints.into_iter().enumerate() {
            let position = *at.entry(hint.target.clone()).or_insert(found.len());
            if position == found.len() {
                found.push(Candidate {
                    votes: 0.0,
                    rank,
                    hint: hint.clone(),
                });
            }
            let candidate = &mut found[position];
            candidate.votes += vote(rank);
            if rank < candidate.rank {
                (candidate.rank, candidate.hint) = (rank, hint);
            }
        }
    }
    // Stable, so equal votes keep the question's file first.
    let by_votes = |a: &Candidate, b: &Candidate| b.votes.total_cmp(&a.votes);
    found.sort_by(by_votes);
    if Instant::now() < deadline {
        let _span = crate::phase_spans::span("explore_model_order");
        let paths = found.iter().map(|file| file.hint.target.as_str());
        let order = model::closest_first(root, &paths.collect::<Vec<_>>(), text, |path| {
            let classified = path_role::classify(path);
            wants.weight(classified.role, classified.retired)
        });
        for (rank, position) in order.into_iter().enumerate() {
            found[position].votes += vote(rank) * searches / 2.0;
        }
        found.sort_by(by_votes);
    }
    found.truncate(LISTED_FILES.max(max_hits));
    let rest = found.split_off(found.len().min(max_hits));
    fused.more_files = rest.into_iter().map(|file| file.hint.target).collect();
    fused.hints = found.into_iter().map(|file| file.hint).collect();
    let hints = &fused.hints;
    (fused.documents).retain(|passage| hints.iter().all(|hint| hint.target != passage.path));
    fused
}
