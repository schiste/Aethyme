//! Line references in results.

use super::*;

/// Decide whether the top content-search hit may be used as an answer.
///
/// Content search locates where the request's vocabulary is defined or
/// concentrated; it never proves callers, dependencies or impact. The top
/// hit is answer-safe only when the search listed and read every file within
/// its budget and one of two rules holds:
///
/// - `exact_symbol_definition`: the top hit defines a symbol whose name the
///   request spelled out (`load_token`, `loadToken` or `load token`), and no
///   other ranked hit defines a symbol of the same name;
/// - `dominant_term_coverage`: the top hit covers at least
///   [`ANSWER_MIN_COVERAGE`] of the request's present term weight and scores
///   at least [`ANSWER_MIN_MARGIN`] times hit 2 (or is the only hit). The
///   scores include the proximity term (see [`rank`]); the margin was chosen
///   on BM25 scores alone, so re-measure it before promotion is re-enabled.
///
/// `signals` is the full ranking, before truncation to the hit count.
pub(in crate::explore) fn answer_safety(signals: &[HitSignal], complete: bool) -> AnswerSafety {
    let unsafe_because = |rule| AnswerSafety { safe: false, rule };
    if !complete {
        return unsafe_because("search_incomplete");
    }
    let Some(top) = signals.first() else {
        return unsafe_because("no_hits");
    };
    if let Some(name) = &top.exact_symbol {
        let duplicated = signals[1..]
            .iter()
            .any(|other| other.exact_symbol.as_ref() == Some(name));
        if !duplicated {
            return AnswerSafety {
                safe: true,
                rule: "exact_symbol_definition",
            };
        }
    }
    if top.coverage < ANSWER_MIN_COVERAGE {
        return unsafe_because(if top.exact_symbol.is_some() {
            "ambiguous_symbol_definition"
        } else {
            "low_term_coverage"
        });
    }
    let clear_margin = signals
        .get(1)
        .is_none_or(|second| top.score >= second.score * ANSWER_MIN_MARGIN);
    if !clear_margin {
        return unsafe_because(if top.exact_symbol.is_some() {
            "ambiguous_symbol_definition"
        } else {
            "no_clear_margin"
        });
    }
    AnswerSafety {
        safe: true,
        rule: "dominant_term_coverage",
    }
}

impl Default for AnswerSafety {
    fn default() -> Self {
        AnswerSafety {
            safe: false,
            rule: "no_hits",
        }
    }
}

impl Default for SourceSearchOptions {
    fn default() -> Self {
        SourceSearchOptions {
            max_hits: DEFAULT_SOURCE_SEARCH_HITS,
            budget: DEFAULT_SOURCE_SEARCH_BUDGET,
            symbol_cache: SymbolCache::HostDefault,
            words: String::new(),
        }
    }
}
