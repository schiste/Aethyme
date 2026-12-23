//! The order in which the source search reads files.
//!
//! The search stops at its wall-time budget, so on a large repository, a cold
//! cache or a busy machine only part of the listing is read. Listing order
//! makes that part arbitrary. Reading the files most likely to rank first
//! makes a partial search lose the least. A complete search reads every file
//! and ranks them the same way in any order.
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;

use super::super::path_role;
use super::super::query_terms::{QueryTerms, may_contain, split_identifier, token_matches};
use super::role_wants::RoleWants;

/// Listing positions, most promising path first. A path's promise is the
/// ranking weight of its role, multiplied by one plus the number of request
/// terms its file name matches. Ties keep listing order.
fn by_promise(paths: &[String], query: &QueryTerms, wants: RoleWants) -> Vec<usize> {
    let mut order = paths
        .par_iter()
        .enumerate()
        .map(|(position, path)| (promise(path, query, wants), position))
        .collect::<Vec<_>>();
    order.par_sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    order.into_iter().map(|(_, position)| position).collect()
}

fn promise(path: &str, query: &QueryTerms, wants: RoleWants) -> f64 {
    let classified = path_role::classify(path);
    let weight = wants.weight(classified.role, classified.retired);
    let file_name = path.rsplit('/').next().unwrap_or(path);
    let stem = file_name.split('.').next().unwrap_or(file_name);
    let lower = stem.to_ascii_lowercase();
    // Most names hold no term, so the substring check spares splitting them.
    if !query
        .terms
        .iter()
        .any(|term| may_contain(&lower, &term.stem))
    {
        return weight;
    }
    let parts = split_identifier(stem);
    let named = query
        .terms
        .iter()
        .filter(|term| parts.iter().any(|part| token_matches(part, &term.stem)))
        .count();
    weight * (1.0 + named as f64)
}

/// Run `scan` on every path in parallel, starting with the most promising.
/// Each worker takes the next path from one shared cursor, because splitting
/// the ordered list between workers would start most of them far down it.
pub(super) fn scan_all<T: Send>(
    paths: &[String],
    query: &QueryTerms,
    wants: RoleWants,
    scan: impl Fn(&str) -> T + Sync,
) -> Vec<T> {
    let order = {
        let _span = crate::phase_spans::span("explore_scan_order");
        by_promise(paths, query, wants)
    };
    let next = AtomicUsize::new(0);
    (0..order.len())
        .into_par_iter()
        .map(|_| scan(&paths[order[next.fetch_add(1, Ordering::Relaxed)]]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_source_files_are_read_before_tests_docs_and_vendored_copies() {
        let paths = [
            "docs/retry.md",
            "src/alpha.rs",
            "src/retry_delay.rs",
            "tests/retry_test.rs",
            "vendor/retry_delay.rs",
        ]
        .map(String::from);
        let query = QueryTerms::parse("Where is the retry delay computed?");
        let order = by_promise(&paths, &query, RoleWants::of(&query));
        let ordered = order.iter().map(|&at| paths[at].as_str());
        assert_eq!(
            ordered.collect::<Vec<_>>(),
            [
                "src/retry_delay.rs",
                "src/alpha.rs",
                "tests/retry_test.rs",
                "docs/retry.md",
                "vendor/retry_delay.rs",
            ]
        );
    }

    #[test]
    fn a_scan_cut_short_has_read_the_most_promising_files() {
        let mut paths = (0..2_000)
            .map(|index| format!("src/module_{index:04}.rs"))
            .collect::<Vec<_>>();
        paths.push("src/zz_retry_delay.rs".into());
        let query = QueryTerms::parse("Where is the retry delay computed?");
        // Every worker may hold one path when the budget of 100 runs out.
        let budget = AtomicUsize::new(0);
        let read = scan_all(&paths, &query, RoleWants::of(&query), |path| {
            (budget.fetch_add(1, Ordering::SeqCst) < 100).then(|| path.to_string())
        });
        assert_eq!(read.len(), paths.len(), "every path is offered once");
        assert!(read.iter().flatten().any(|p| p == "src/zz_retry_delay.rs"));
    }
}
