//! Line references in results.

use super::*;

pub(in crate::explore) fn inspect_with(
    repo: &Path,
    request: &str,
    options: &SourceSearchOptions,
) -> SourceFallback {
    let started = Instant::now();
    let deadline = started + options.budget;
    let mut result = SourceFallback {
        listing: "none",
        budget_ms: options.budget.as_millis() as u64,
        max_hits: options.max_hits,
        ..SourceFallback::default()
    };
    let Ok(root) = repo.canonicalize() else {
        return result;
    };
    let mut query = QueryTerms::parse(request);
    let mut guessed = QueryTerms::parse(&options.words);
    if query.is_empty() {
        query = std::mem::take(&mut guessed);
    }
    result.terms = query.terms.iter().map(|term| term.text.clone()).collect();

    if query.is_empty() {
        let listing = listing::search(&root, deadline, |_| Vec::<Scan>::new());
        result.listing = listing.source;
        result.listed_files = listing.listed;
        let incomplete_reason = listing.incomplete_reason;
        result.complete = incomplete_reason.is_none();
        result.truncated = !result.complete;
        result.incomplete_reason = incomplete_reason;
        result.elapsed_ms = started.elapsed().as_millis() as u64;
        return result;
    }

    let index = SymbolIndex::open(
        &root,
        match &options.symbol_cache {
            SymbolCache::HostDefault => symbol_index::default_location(&root),
            SymbolCache::Under(base) => Some(symbol_index::location_under(base, &root)),
            SymbolCache::Disabled => None,
        },
    );
    let wants = RoleWants::of(&query);
    let queries = if guessed.is_empty() {
        vec![&query]
    } else {
        vec![&query, &guessed]
    };
    let promising = [&query.terms[..], &guessed.terms].concat();
    let searched = listing::search(&root, deadline, |paths| {
        scan_order::scan_all(paths, &promising, wants, |path| {
            scan_file(&root, path, &queries, &index, deadline)
        })
    });
    result.listing = searched.source;
    result.listed_files = searched.listed;
    let mut incomplete_reason = searched.incomplete_reason;

    let mut files = Vec::new();
    let mut guessed_files = Vec::new();
    let mut budget_skipped = false;
    for scans in searched.scans {
        // A file that could not be read has one result, whatever the queries.
        let mut scans = scans.into_iter();
        let scan = scans.next().unwrap_or(Scan::Skipped);
        if let Some(Scan::Searched(file)) = scans.next() {
            guessed_files.push(*file);
        }
        match scan {
            Scan::Searched(file) => files.push(*file),
            Scan::Skipped => result.skipped_files += 1,
            Scan::Unavailable => {
                result.skipped_files += 1;
                incomplete_reason.get_or_insert("source_unavailable");
            }
            Scan::OutOfBudget => budget_skipped = true,
        }
    }
    if budget_skipped && incomplete_reason.is_none() {
        incomplete_reason = Some("time_budget_exhausted");
    }
    result.scanned_files = files.len();
    let seen = incomplete_reason.is_none().then(|| {
        files
            .iter()
            .map(|file| file.path.clone())
            .collect::<HashSet<_>>()
    });
    result.symbol_index = index.finish(seen.as_ref());
    result.complete = incomplete_reason.is_none();
    result.incomplete_reason = incomplete_reason;

    let max_hits = options.max_hits;
    let described = max_hits.max(LISTED_FILES);
    let mut rankings = vec![rank(&query, &files, max_hits, described)];
    let first = rankings[0].hints.first().map(|hint| hint.target.clone());
    let text = if options.words.is_empty() {
        request
    } else {
        &options.words
    };
    if !guessed.is_empty() {
        rankings.push(rank(&guessed, &guessed_files, max_hits, described));
    }
    let ranked = fuse(&root, (text, wants), rankings, max_hits, deadline);
    result.answer_safety = answer_safety(&ranked.signals, result.complete);
    let top = ranked.hints.first().map(|hint| &hint.target);
    if top.is_some() && top != first.as_ref() {
        // The rule describes the question's own first file.
        result.answer_safety = AnswerSafety {
            safe: false,
            rule: "reordered",
        };
    }
    result.truncated = !result.complete || ranked.signals.len() > options.max_hits;
    result.hints = ranked.hints;
    result.more_files = ranked.more_files;
    result.documents = ranked.documents;
    if !result.hints.is_empty() {
        result.subsystems.push(ExploreSubsystem {
            rank: 1,
            id: "bounded_source_fallback".into(),
            label: "Source locations to verify".into(),
            role: "navigation_only".into(),
            confidence: result.hints[0].confidence,
            paths: result
                .hints
                .iter()
                .filter_map(|hint| hint.path.clone())
                .collect(),
            token_subsystems: vec![],
            top_verification_targets: result
                .hints
                .iter()
                .map(|hint| ExploreSubsystemTarget {
                    kind: hint.kind.clone(),
                    target: hint.target.clone(),
                    path: hint.path.clone(),
                    reason: hint.reason.clone(),
                    confidence: hint.confidence,
                })
                .collect(),
            signals: vec!["bounded_content_search".into()],
            missing_coverage_warnings: vec![
                "No graph: callers, dependency closure, test selection and documentation impact are unavailable".into(),
            ],
        });
    }
    result.elapsed_ms = started.elapsed().as_millis() as u64;
    result
}
