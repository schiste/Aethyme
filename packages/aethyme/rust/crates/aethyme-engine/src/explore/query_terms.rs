//! Request tokenization for the graph-free source search.
//!
//! A request is reduced to its meaningful terms: English function words and
//! generic question vocabulary are dropped, identifiers are split on
//! camelCase / snake_case / kebab-case boundaries, and every term carries a
//! light suffix-stripped stem so `caching`, `cached` and `cache` meet on
//! `cach`. Matching is prefix-at-an-identifier-boundary, never a raw
//! substring, so a short stem such as `log` does not match inside `dialog`.

mod boundaries;
mod matching;
mod stemming;
mod stop_words;
use boundaries::sub_token_end;
pub(super) use boundaries::token_count;
pub(super) use matching::{boundary_matches, may_contain, token_matches};
pub(super) use stemming::{split_identifier, stem};
use stop_words::STOP_WORDS;

const MAX_TERMS: usize = 16;
/// Longest run of adjacent request words joined into a compound.
const MAX_COMPOUND_PARTS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Term {
    /// Lowercase surface form as written in the request.
    pub text: String,
    /// Suffix-stripped prefix used for matching.
    pub stem: String,
}

#[derive(Debug, Clone, Default)]
pub(super) struct QueryTerms {
    pub terms: Vec<Term>,
    /// Lowercase identifiers with separators removed: identifiers written in
    /// the request (`load_token` -> `loadtoken`) and adjacent word pairs
    /// (`load token` -> `loadtoken`). Used for exact symbol-name matching.
    pub compounds: Vec<String>,
    /// Text the request quotes verbatim (see [`super::quoted_phrase`]),
    /// matched whole and scored after the compounds.
    pub phrases: Vec<String>,
}

impl QueryTerms {
    pub fn parse(request: &str) -> Self {
        let mut out = QueryTerms {
            phrases: super::quoted_phrase::phrases(request),
            ..QueryTerms::default()
        };
        // Consecutive meaningful parts; a stopword breaks the run.
        let mut run: Vec<String> = Vec::new();
        for word in request
            .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
            .filter(|word| !word.is_empty())
        {
            let parts = split_identifier(word);
            if parts.len() >= 2 {
                push_unique(&mut out.compounds, parts.concat());
            }
            let meaningful = parts
                .into_iter()
                .filter(|part| part.len() >= 3 && !part.chars().all(|ch| ch.is_ascii_digit()))
                .filter(|part| !STOP_WORDS.contains(&part.as_str()))
                .collect::<Vec<_>>();
            if meaningful.is_empty() {
                run.clear();
                continue;
            }
            for part in meaningful {
                run.push(part.clone());
                for length in 2..=MAX_COMPOUND_PARTS.min(run.len()) {
                    push_unique(&mut out.compounds, run[run.len() - length..].concat());
                }
                if out.terms.len() < MAX_TERMS && !out.terms.iter().any(|term| term.text == part) {
                    out.terms.push(Term {
                        stem: stem(&part),
                        text: part,
                    });
                }
            }
        }
        out
    }

    /// Nothing to search for: no term and no quoted phrase (`'fr-FR'` alone
    /// has no term long enough to keep).
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty() && self.phrases.is_empty()
    }

    pub fn mentions(&self, words: &[&str]) -> bool {
        self.terms
            .iter()
            .any(|term| words.contains(&term.text.as_str()))
    }
}

fn push_unique(values: &mut Vec<String>, value: String) {
    if value.len() >= 6 && !values.contains(&value) {
        values.push(value);
    }
}

/// True when `stem` occurs in `line` starting at an identifier boundary
/// (see [`boundary_matches`]). `lower` must be `line.to_ascii_lowercase()`.
#[cfg(test)]
pub(super) fn occurs_at_boundary(line: &str, lower: &str, stem: &str) -> bool {
    boundary_matches(line, lower, stem).next().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_split_on_case_and_separators() {
        assert_eq!(split_identifier("loadToken"), ["load", "token"]);
        assert_eq!(split_identifier("HTTPServer"), ["http", "server"]);
        assert_eq!(split_identifier("retry_backoff"), ["retry", "backoff"]);
        assert_eq!(split_identifier("v2Parser"), ["v2", "parser"]);
    }

    #[test]
    fn stems_converge_on_inflections() {
        for group in [
            &["cache", "caches", "cached", "caching"][..],
            &["retry", "retries", "retried", "retrying"],
            &[
                "validate",
                "validates",
                "validated",
                "validating",
                "validation",
            ],
            &["parse", "parser", "parses", "parsing"],
            &["run", "running"],
            &["stop", "stopped"],
            &["class", "classes"],
            &["match", "matches", "matching"],
            &["configure", "configurable"],
        ] {
            let stems = group.iter().map(|word| stem(word)).collect::<Vec<_>>();
            assert!(
                stems.iter().all(|s| *s == stems[0]),
                "{group:?} -> {stems:?}"
            );
        }
        for kept in [
            "class", "status", "analysis", "pass", "fall", "user", "order", "need",
        ] {
            assert!(stem(kept).len() >= 3, "{kept}");
        }
        assert_eq!(stem("status"), "status");
        assert_eq!(stem("pass"), "pass");
        assert_eq!(stem("run"), "run");
    }

    #[test]
    fn requests_drop_stopwords_and_keep_compounds() {
        let query = QueryTerms::parse("Where is the retry backoff for loadToken decided?");
        let texts = query
            .terms
            .iter()
            .map(|term| term.text.as_str())
            .collect::<Vec<_>>();
        assert_eq!(texts, ["retry", "backoff", "load", "token"]);
        assert!(query.compounds.contains(&"loadtoken".to_string()));
        assert!(query.compounds.contains(&"retrybackoff".to_string()));
        let query = QueryTerms::parse("the retry throttle window");
        for compound in ["retrythrottle", "throttlewindow", "retrythrottlewindow"] {
            assert!(
                query.compounds.contains(&compound.to_string()),
                "{compound}"
            );
        }
    }

    #[test]
    fn inflected_sub_tokens_match_the_request_stem() {
        let line = "fn retriesLeft() { retried += 1; retryCount; backOff }";
        let lower = line.to_ascii_lowercase();
        assert_eq!(boundary_matches(line, &lower, &stem("retries")).count(), 3);
        assert_eq!(boundary_matches(line, &lower, "backoff").count(), 1);
        assert_eq!(
            boundary_matches("entries", "entries", &stem("retries")).count(),
            0
        );
        assert!(token_matches("validation", &stem("validate")));
        assert!(token_matches("config", &stem("config")));
        assert!(token_matches("configuration", &stem("config")));
        assert!(may_contain("the retries", &stem("retry")));
    }

    #[test]
    fn matching_requires_an_identifier_boundary() {
        let line = "let dialogBox = openLogin(fooLog);";
        let lower = line.to_ascii_lowercase();
        assert!(occurs_at_boundary(line, &lower, "login"));
        assert!(occurs_at_boundary(line, &lower, "log"));
        assert!(!occurs_at_boundary("dialog()", "dialog()", "log"));
        assert!(occurs_at_boundary("x.é_cache", "x.é_cache", "cach"));
    }

    #[test]
    fn every_boundary_match_is_reported() {
        let line = "cacheKey = cache.get(cachedKey) + recache";
        let lower = line.to_ascii_lowercase();
        assert_eq!(boundary_matches(line, &lower, "cach").count(), 3);
        assert_eq!(
            boundary_matches(line, &lower, "key").collect::<Vec<_>>(),
            [5, 27]
        );
        assert_eq!(token_count("let x_y = foo(1, bar);"), 5);
    }

    #[test]
    fn question_phrasing_is_not_a_term() {
        let query = QueryTerms::parse(
            "Which file handles the code that is implemented to decide how retries back off?",
        );
        let texts = query
            .terms
            .iter()
            .map(|term| term.text.as_str())
            .collect::<Vec<_>>();
        assert_eq!(texts, ["retries", "back", "off"]);
        let query = QueryTerms::parse("Where would I change what calls the session cache?");
        let texts = query
            .terms
            .iter()
            .map(|term| term.text.as_str())
            .collect::<Vec<_>>();
        assert_eq!(texts, ["session", "cache"]);
    }
}
