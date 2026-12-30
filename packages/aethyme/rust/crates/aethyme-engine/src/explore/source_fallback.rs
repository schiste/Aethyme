//! Bounded, read-only content search when no trustworthy graph is available.
//!
//! The repository's files (tracked plus untracked-but-not-ignored, as Git
//! reports them, hidden paths left out except shared tooling folders such as
//! `.github/`) are searched in full for the request's meaningful terms and
//! ranked by BM25F (see [`bm25f`]) over the file name, directory names,
//! definition names from the on-demand symbol index, code lines and comment
//! lines, scaled by a generic path role (source over tests, docs, vendored
//! and generated code). The reported span is the densest window of distinct
//! matched terms or the best-matching definition. A file whose terms occur
//! together in such a window scores higher than one that mentions them apart.
//! The search is bounded by wall time, not by a file count, reads the most
//! promising paths first (see [`scan_order`]) and reports whether it finished. Results are lexical navigation hints, never evidence
//! of callers or impact closure.
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rayon::prelude::*;
use serde::Serialize;

use super::path_role::{self, PathRole};
use super::query_terms::{
    QueryTerms, boundary_matches, may_contain, split_identifier, token_count, token_matches,
};
use super::quoted_phrase;
use super::symbol_index::{self, Definition, IndexStats, Stamp, SymbolIndex};
use super::{AnswerItem, ExploreSubsystem, ExploreSubsystemTarget};
use bm25f::{Corpus, Document, Field};
use listing::Population;
use role_wants::RoleWants;

mod document;
mod documents;
mod fused;
mod git_listing;
mod inspect;
mod line_kind;
mod line_ref;
mod passages;
mod path_match;
mod report;
mod safety;
mod scan;
mod source_text;
mod windows;
use document::{document, field_lengths};
pub use documents::DocumentPassage;
use documents::best_documents;
use fused::fuse;
use git_listing::{git_listing, visible, walk};
pub(super) use inspect::inspect_with;
use line_kind::{is_comment_line, is_definition_line, is_import_line, mask_weight};
use passages::best_passages;
use path_match::{part_matches, path_parts};
pub(super) use safety::answer_safety;
use scan::scan_file;
use source_text::{Source, read_source};
use windows::{best_symbol, best_window};

/// Files larger than this are treated as data, not source, and skipped.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Upper bound on the path listing itself (NUL-separated bytes).
const MAX_LISTING_BYTES: u64 = 64 * 1024 * 1024;
/// Only the first bytes of a very long (minified) line are searched.
const MAX_LINE_BYTES: usize = 1024;
/// Matched lines remembered per file for window scoring.
const MAX_MATCHED_LINES: usize = 512;
/// Lines spanned by one proximity window.
const WINDOW_LINES: u32 = 6;
const MAX_LINE_REFS: usize = 3;
/// Weight of the best window's idf mass in a file's score (see [`rank`]).
const PROXIMITY_WEIGHT: f64 = 1.0;
/// Occurrences of one term counted per line: enough to measure density
/// without letting one pathological line dominate.
const MAX_MATCHES_PER_LINE: u32 = 8;

/// Term coverage the top hit needs for the coverage rule of
/// [`answer_safety`].
const ANSWER_MIN_COVERAGE: f64 = 0.8;
/// How far the top hit must out-score hit 2 for the coverage rule.
const ANSWER_MIN_MARGIN: f64 = 1.5;

pub const DEFAULT_SOURCE_SEARCH_HITS: usize = 8;
/// Ranked files named in all, the hints included. On 165 development
/// questions the file asked for is among the first 8 for 74% and among the
/// first 25 for 86%; the 17 further paths take about 760 bytes.
const LISTED_FILES: usize = 25;
pub const DEFAULT_SOURCE_SEARCH_BUDGET: Duration = Duration::from_millis(2_000);

/// Where the on-demand symbol index is cached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolCache {
    /// The host cache directory (`AETHYME_HOST_CACHE_DIR`, `XDG_CACHE_HOME`,
    /// or the platform cache directory); not persisted for repositories under
    /// the system temp directory unless a cache directory is named explicitly.
    HostDefault,
    /// An explicit base directory (tests, embedding callers).
    Under(PathBuf),
    /// Parse on demand without persisting.
    Disabled,
}

/// Knobs for the graph-free source search.
#[derive(Debug, Clone)]
pub struct SourceSearchOptions {
    /// Ranked files returned (the navigation hint count).
    pub max_hits: usize,
    /// Wall-time budget for listing, reading, parsing and ranking.
    pub budget: Duration,
    pub symbol_cache: SymbolCache,
    /// Names the caller guesses the code uses (empty: none). They are searched
    /// on their own and the two rankings are merged (see [`fuse`]).
    pub words: String,
}

#[derive(Default)]
pub(super) struct SourceFallback {
    pub hints: Vec<AnswerItem>,
    /// Paths ranked after the hints, up to [`LISTED_FILES`] in all.
    pub more_files: Vec<String>,
    /// Documentation that ranked below the hints.
    pub documents: Vec<DocumentPassage>,
    pub subsystems: Vec<ExploreSubsystem>,
    /// Files whose full content was searched.
    pub scanned_files: usize,
    /// Files the listing produced (after hidden-path filtering).
    pub listed_files: usize,
    /// Binary, oversized, or unreadable files.
    pub skipped_files: usize,
    /// Every listed file was searched within the budget.
    pub complete: bool,
    /// Why the search is incomplete (`None` when complete).
    pub incomplete_reason: Option<&'static str>,
    /// More hits existed than were returned, or the search was incomplete.
    pub truncated: bool,
    pub listing: &'static str,
    pub terms: Vec<String>,
    pub elapsed_ms: u64,
    pub budget_ms: u64,
    pub max_hits: usize,
    pub symbol_index: IndexStats,
    /// Whether the top hit is strong enough to be used as an answer.
    pub answer_safety: AnswerSafety,
}

/// Ranking facts [`answer_safety`] reads, one per ranked hit.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct HitSignal {
    pub score: f64,
    /// Share of the idf weight of the present request terms the hit matched.
    pub coverage: f64,
    /// Separator-free lowercase name of a definition the request named
    /// exactly (`load_token` for a request mentioning `load token`).
    pub exact_symbol: Option<String>,
}

/// The verdict of [`answer_safety`]: `rule` names the rule that held, or
/// the first reason none did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct AnswerSafety {
    pub safe: bool,
    pub rule: &'static str,
}

#[cfg(test)]
pub(super) fn inspect(repo: &Path, request: &str) -> SourceFallback {
    inspect_with(repo, request, &SourceSearchOptions::default())
}

// ── listing ─────────────────────────────────────────────────────────────

enum GitListing {
    Listed(Vec<String>, Option<&'static str>),
    TimedOut,
    NotARepository,
}

// ── scanning ────────────────────────────────────────────────────────────

enum Scan {
    Searched(Box<ScannedFile>),
    Skipped,
    Unavailable,
    OutOfBudget,
}

struct MatchedLine {
    line: u32,
    mask: u32,
    definition: bool,
    /// An import or include line: evidence the file uses a name, not where
    /// the behavior is.
    import: bool,
}

struct ScannedFile {
    path: String,
    role: PathRole,
    retired: bool,
    /// Term occurrences per term: `[code, comment]`.
    tf: Vec<[u32; 2]>,
    /// Tokens on code and comment lines.
    tokens: [u32; 2],
    lines: Vec<MatchedLine>,
    definitions: Vec<Definition>,
    /// Occurrences of each quoted request phrase.
    phrase_tf: Vec<u32>,
}

const ALL_FIELDS: [Field; bm25f::FIELD_COUNT] = [
    Field::Name,
    Field::Dir,
    Field::Symbol,
    Field::Code,
    Field::Comment,
];

struct SymbolMatch<'a> {
    definition: &'a Definition,
    score: f64,
    exact: bool,
}

/// Lines a one-line (keyword-found) definition is taken to span when no
/// later definition bounds it.
const PASSAGE_FALLBACK_LINES: u32 = 60;

/// Share of the best coverage within which a shorter passage is preferred.
const PASSAGE_NEAR_BEST: f64 = 0.9;
/// Passages reported per file.
const MAX_PASSAGES: usize = 2;

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum LineRef<'a> {
    Definition {
        line: u32,
        end_line: u32,
        symbol: &'a str,
        symbol_kind: &'a str,
    },
    Match {
        line: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        end_line: Option<u32>,
    },
    DefinitionLine {
        line: u32,
    },
}

#[cfg(test)]
#[test]
fn typed_line_references_preserve_range_and_singleton_shapes() {
    use serde_json::json;
    let single = LineRef::Match {
        line: 3,
        end_line: None,
    };
    assert_eq!(json!(single), json!({"kind":"match","line":3}));
    assert!(single.covers(3) && !single.covers(4));
    let def = LineRef::Definition {
        line: 4,
        end_line: 8,
        symbol: "run",
        symbol_kind: "fn",
    };
    assert_eq!(
        json!(def),
        json!({"kind":"definition","line":4,"end_line":8,"symbol":"run","symbol_kind":"fn"})
    );
    assert!(def.covers(4) && def.covers(8) && !def.covers(9));
    assert_eq!(
        json!(LineRef::DefinitionLine { line: 1 }),
        json!({"kind":"definition_line","line":1})
    );
}

#[derive(Default)]
struct Ranked {
    hints: Vec<AnswerItem>,
    more_files: Vec<String>,
    documents: Vec<DocumentPassage>,
    signals: Vec<HitSignal>,
}

/// Rank `files`. The first `max_hits` are the hints; `described` of the ranked
/// files, at least that many, get one built.
fn rank(query: &QueryTerms, files: &[ScannedFile], max_hits: usize, described: usize) -> Ranked {
    // Field-length averages and idf come from every searched file, not
    // only the ones that match a term (the only ones ranked). Reuse these
    // lengths for matching documents instead of calculating them twice.
    let lengths = files.par_iter().map(field_lengths).collect::<Vec<_>>();
    let (candidates, documents): (Vec<&ScannedFile>, Vec<Document>) = files
        .par_iter()
        .zip(lengths.par_iter())
        .filter_map(|(file, &length)| Some((file, document(file, query, length)?)))
        .unzip();
    let mut corpus = Corpus::new(
        &documents,
        query.terms.len() + query.compounds.len() + query.phrases.len(),
        &lengths,
    );
    // A compound is a guess that adjacent request words name one thing; it
    // may count as much as matching the request terms it is made of, never
    // more. A quoted phrase is the request saying so outright and keeps its
    // own rarity.
    for (index, compound) in query.compounds.iter().enumerate() {
        let parts = query
            .terms
            .iter()
            .enumerate()
            .filter(|(_, term)| compound.contains(term.text.as_str()))
            .map(|(bit, _)| corpus.idf[bit])
            .sum::<f64>();
        let phrase = &mut corpus.idf[query.terms.len() + index];
        *phrase = phrase.min(parts);
    }
    let idf = &corpus.idf[..query.terms.len()];
    let term_mask = |doc: &Document, fields: &[Field]| {
        (0..query.terms.len())
            .filter(|&bit| {
                fields
                    .iter()
                    .any(|field| doc.tf[bit][*field as usize] > 0.0)
            })
            .fold(0u32, |mask, bit| mask | (1 << bit))
    };
    // Share of idf weight counts only terms present somewhere in the corpus.
    let present = documents
        .iter()
        .fold(0u32, |all, doc| all | term_mask(doc, &ALL_FIELDS));
    let present_total = mask_weight(present, idf);
    let wants = RoleWants::of(query);

    let mut scored = Vec::new();
    for (file, doc) in candidates.into_iter().zip(&documents) {
        // A directory-only match says nothing about this file in particular.
        let matched = term_mask(
            doc,
            &[Field::Name, Field::Symbol, Field::Code, Field::Comment],
        );
        if matched == 0 && !file.phrase_tf.iter().any(|&count| count > 0) {
            continue;
        }
        let coverage = if present_total > 0.0 {
            (mask_weight(matched, idf) / present_total).min(1.0)
        } else {
            0.0
        };
        let role_weight = wants.weight(file.role, file.retired);
        // BM25 saturates each term's frequency, so a large file that
        // mentions every term somewhere scores nearly as high per term as
        // the small file about them, and wins on breadth alone. The idf
        // weight of the terms that occur together in its best window, in
        // the same units as one term's score, favors the file where the
        // request's terms meet.
        let proximity = best_window(&file.lines, idf).map_or(0.0, |window| window.3);
        let score = (corpus.score(doc) + PROXIMITY_WEIGHT * proximity) * role_weight;
        if score <= 0.0 {
            continue;
        }
        let symbol = best_symbol(&file.definitions, query, idf);
        scored.push((score, file, matched, coverage, symbol));
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.path.cmp(&b.1.path)));

    // Safety must consider the entire ranking, including duplicate exact
    // symbols beyond the output limit. Detailed passage and JSON construction
    // is needed only for hits that will actually be returned.
    let signals = scored
        .iter()
        .map(|(score, _, _, coverage, symbol)| HitSignal {
            score: *score,
            coverage: *coverage,
            exact_symbol: symbol
                .as_ref()
                .filter(|symbol| symbol.exact)
                .map(|symbol| split_identifier(&symbol.definition.name).concat()),
        })
        .collect();
    let below = scored.iter().skip(max_hits);
    let documents = best_documents(below.map(|(score, file, ..)| (*score, *file)), wants, idf);
    let more_files = scored
        .iter()
        .take(LISTED_FILES)
        .skip(max_hits)
        .map(|(_, file, ..)| file.path.clone())
        .collect();
    let hints = scored
        .into_iter()
        .take(described)
        .map(|(score, file, matched, coverage, symbol)| {
            let window = best_window(&file.lines, idf);
            let mut line_refs = Vec::new();
            let covered = |refs: &[LineRef<'_>], line: u32| refs.iter().any(|r| r.covers(line));
            // Highest coverage first, then the best window and uncovered definitions.
            let passages = best_passages(file, query, idf);
            if let Some((def, end)) = passages.first() {
                line_refs.push(LineRef::definition(def, *end));
            }
            if let Some((start, end, _, _)) = window
                && !(covered(&line_refs, start) && covered(&line_refs, end))
            {
                line_refs.push(LineRef::Match {
                    line: start,
                    end_line: Some(end),
                });
            }
            if let Some((def, end)) = passages.get(1)
                && !covered(&line_refs, def.start_line)
            {
                line_refs.push(LineRef::definition(def, *end));
            }
            if let Some(symbol) = &symbol
                && !covered(&line_refs, symbol.definition.start_line)
            {
                line_refs.push(LineRef::definition(
                    symbol.definition,
                    symbol.definition.end_line,
                ));
            }
            if let Some(line) = file.lines.iter().find(|line| line.definition)
                && !covered(&line_refs, line.line)
            {
                line_refs.push(LineRef::DefinitionLine { line: line.line });
            }
            if line_refs.is_empty()
                && let Some(line) = file.lines.first()
            {
                line_refs.push(LineRef::Match {
                    line: line.line,
                    end_line: None,
                });
            }
            line_refs.truncate(MAX_LINE_REFS);

            let matched_terms = query
                .terms
                .iter()
                .enumerate()
                .filter(|(bit, _)| matched & (1 << bit) != 0)
                .map(|(_, term)| term.text.clone())
                .collect::<Vec<_>>();
            let mut reason = format!(
                "Content search matched {}/{} request terms ({})",
                matched_terms.len(),
                query.terms.len(),
                matched_terms.join(", ")
            );
            if let Some(symbol) = &symbol {
                reason.push_str(&format!(
                    "; defines `{}` ({}) at line {}",
                    symbol.definition.name, symbol.definition.kind, symbol.definition.start_line
                ));
            }
            // The navigation-only caveat is stated once, in `trust_policy`;
            // repeating it on every hint and subsystem target cost ~1.4k
            // characters per call.
            reason.push_str(&format!("; {} file", file.role.as_str()));
            let confidence = ((0.25 + 0.45 * coverage) * 100.0).round() / 100.0;
            AnswerItem {
                kind: "source_file".into(),
                target: file.path.clone(),
                path: Some(file.path.clone()),
                status: "navigation_hint".into(),
                confidence,
                reason,
                role: "source_navigation".into(),
                evidence: serde_json::json!({
                    "source": "bounded_content_search",
                    "graph_available": false,
                    "score": (score * 1000.0).round() / 1000.0,
                    "path_role": file.role.as_str(),
                    "matched_terms": matched_terms,
                    "term_coverage": (coverage * 100.0).round() / 100.0,
                    "symbol_match": symbol.as_ref().map(|symbol| serde_json::json!({
                        "name": symbol.definition.name,
                        "kind": symbol.definition.kind,
                        "exact": symbol.exact,
                    })),
                    "line_refs": line_refs,
                }),
            }
        })
        .collect();
    Ranked {
        hints,
        more_files,
        documents,
        signals,
    }
}

mod bm25f;
mod listing;
mod role_wants;
mod scan_order;
#[cfg(test)]
mod tests;

mod knowledge;
pub(super) use knowledge::{document_paths, knowledge_paths};
