//! Bounded, read-only content search when no trustworthy graph is available.
//!
//! The repository's files (tracked plus untracked-but-not-ignored, as Git
//! reports them) are searched in full for the request's meaningful terms and
//! ranked by BM25F (see [`bm25f`]) over the file name, directory names,
//! definition names from the on-demand symbol index, code lines and comment
//! lines, scaled by a generic path role (source over tests, docs, vendored
//! and generated code). The reported span is the densest window of distinct
//! matched terms or the best-matching definition. A file whose terms occur
//! together in such a window scores higher than one that mentions them apart.
//! The search is bounded by wall time, not by a file count, and reports
//! whether it finished. Results are lexical navigation hints, never evidence
//! of callers or impact closure.
use std::collections::HashSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rayon::prelude::*;

use super::path_role::{self, PathRole};
use super::query_terms::{
    QueryTerms, boundary_matches, may_contain, split_identifier, token_count, token_matches,
};
use super::quoted_phrase;
use super::symbol_index::{self, Definition, IndexStats, Stamp, SymbolIndex};
use super::{AnswerItem, ExploreSubsystem, ExploreSubsystemTarget};
use bm25f::{Corpus, Document, Field};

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
}

impl Default for SourceSearchOptions {
    fn default() -> Self {
        SourceSearchOptions {
            max_hits: DEFAULT_SOURCE_SEARCH_HITS,
            budget: DEFAULT_SOURCE_SEARCH_BUDGET,
            symbol_cache: SymbolCache::HostDefault,
        }
    }
}

#[derive(Default)]
pub(super) struct SourceFallback {
    pub hints: Vec<AnswerItem>,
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

impl Default for AnswerSafety {
    fn default() -> Self {
        AnswerSafety {
            safe: false,
            rule: "no_hits",
        }
    }
}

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
pub(super) fn answer_safety(signals: &[HitSignal], complete: bool) -> AnswerSafety {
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

impl SourceFallback {
    pub fn observability(&self) -> serde_json::Value {
        serde_json::json!({
            "mode": "bounded_content_search",
            "listing": self.listing,
            "listed_files": self.listed_files,
            "scanned_files": self.scanned_files,
            "skipped_files": self.skipped_files,
            "max_bytes_per_file": MAX_FILE_BYTES,
            "budget_ms": self.budget_ms,
            "elapsed_ms": self.elapsed_ms,
            "complete": self.complete,
            "reason": self.incomplete_reason,
            "max_hits": self.max_hits,
            "terms": self.terms,
            "scoring": {
                "model": "bm25f",
                "k1": bm25f::K1,
                "fields": ["name", "dir", "symbol", "code", "comment"],
                "weights": bm25f::FIELDS.map(|field| field.weight),
                "b": bm25f::FIELDS.map(|field| field.b),
                "proximity_weight": PROXIMITY_WEIGHT,
                "proximity_window_lines": WINDOW_LINES,
            },
            "answer_safety": {
                "safe": self.answer_safety.safe,
                "rule": self.answer_safety.rule,
            },
            "symbol_index": {
                "cached_files": self.symbol_index.cached_files,
                "cache_hits": self.symbol_index.hits,
                "parsed_files": self.symbol_index.parsed,
                "persisted": self.symbol_index.persisted,
            },
        })
    }
}

#[cfg(test)]
pub(super) fn inspect(repo: &Path, request: &str) -> SourceFallback {
    inspect_with(repo, request, &SourceSearchOptions::default())
}

pub(super) fn inspect_with(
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
    let query = QueryTerms::parse(request);
    result.terms = query.terms.iter().map(|term| term.text.clone()).collect();

    let listing = list_files(&root, deadline);
    result.listing = listing.source;
    result.listed_files = listing.paths.len();
    let mut incomplete_reason = listing.incomplete_reason;

    if query.is_empty() {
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
    let scans = listing
        .paths
        .par_iter()
        .map(|path| scan_file(&root, path, &query, &index, deadline))
        .collect::<Vec<_>>();

    let mut files = Vec::new();
    let mut budget_skipped = false;
    for scan in scans {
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

    let (ranked, signals) = rank(&query, &files, options.max_hits);
    result.answer_safety = answer_safety(&signals, result.complete);
    result.truncated = !result.complete || signals.len() > options.max_hits;
    result.hints = ranked;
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

// ── listing ─────────────────────────────────────────────────────────────

struct Listing {
    paths: Vec<String>,
    source: &'static str,
    incomplete_reason: Option<&'static str>,
}

fn list_files(root: &Path, deadline: Instant) -> Listing {
    match git_listing(root, deadline, None, None) {
        GitListing::Listed(paths, incomplete_reason) => Listing {
            paths,
            source: "git",
            incomplete_reason,
        },
        GitListing::TimedOut => Listing {
            paths: Vec::new(),
            source: "git",
            incomplete_reason: Some("time_budget_exhausted"),
        },
        GitListing::NotARepository => {
            let mut paths = Vec::new();
            let complete = walk(root, root, deadline, &mut paths);
            paths.sort();
            Listing {
                paths,
                source: "filesystem",
                incomplete_reason: (!complete).then_some("time_budget_exhausted"),
            }
        }
    }
}

enum GitListing {
    Listed(Vec<String>, Option<&'static str>),
    TimedOut,
    NotARepository,
}

/// Tracked files plus untracked files Git does not ignore: the files a
/// developer would search, without secrets or build output named in
/// `.gitignore`. Hidden paths (`.env`, `.git/`) are always excluded.
fn git_listing(
    root: &Path,
    deadline: Instant,
    literal: Option<&str>,
    documents_tracked_only: Option<bool>,
) -> GitListing {
    let Ok(mut child) = Command::new("git")
        .args(["ls-files", "-t", "--cached"])
        .args(if documents_tracked_only == Some(true) {
            &[][..]
        } else {
            &["--others", "--exclude-standard"][..]
        })
        .args(["-z", "--"])
        .args(if documents_tracked_only.is_some() {
            &["*.md", "*.mdx", "*.rst", "*.txt"][..]
        } else {
            &[]
        })
        .args(literal.map(|path| format!(":(literal,icase){path}")))
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return GitListing::NotARepository;
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return GitListing::NotARepository;
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = stdout.take(MAX_LISTING_BYTES + 1).read_to_end(&mut bytes);
        let _ = sender.send((read, bytes));
    });
    let wait = deadline.saturating_duration_since(Instant::now());
    let Ok((read, mut bytes)) = receiver.recv_timeout(wait) else {
        let _ = child.kill();
        let _ = child.wait();
        return GitListing::TimedOut;
    };
    let mut incomplete_reason = None;
    if bytes.len() as u64 > MAX_LISTING_BYTES {
        incomplete_reason = Some("listing_too_large");
        let _ = child.kill();
        bytes.truncate(MAX_LISTING_BYTES as usize);
        match bytes.iter().rposition(|byte| *byte == 0) {
            Some(last) => bytes.truncate(last + 1),
            None => bytes.clear(),
        }
    }
    let status = child.wait();
    if read.is_err()
        || (incomplete_reason.is_none() && !status.is_ok_and(|status| status.success()))
    {
        return GitListing::NotARepository;
    }
    let mut paths = Vec::new();
    for entry in bytes
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        if entry.len() < 3 || entry[1] != b' ' {
            incomplete_reason.get_or_insert("listing_malformed");
            continue;
        }
        let Ok(path) = std::str::from_utf8(&entry[2..]) else {
            incomplete_reason.get_or_insert("unrepresentable_path");
            continue;
        };
        if !visible(path) {
            continue;
        }
        if entry[0] == b'S' {
            // The index still lists sparse-omitted files even though their
            // content cannot be scanned in this checkout. Preserve the cache
            // and withdraw complete-search claims, including empty queries.
            incomplete_reason.get_or_insert("sparse_checkout");
        }
        paths.push(path.to_string());
    }
    paths.sort();
    paths.dedup();
    GitListing::Listed(paths, incomplete_reason)
}

fn visible(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path).components().all(|component| {
            matches!(component, Component::Normal(name) if !name.to_string_lossy().starts_with('.'))
        })
}

/// Filesystem walk for directories that are not Git repositories: hidden
/// entries and symlinks are skipped. Returns false when the deadline hit.
fn walk(root: &Path, dir: &Path, deadline: Instant, out: &mut Vec<String>) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return true;
    };
    for entry in entries.flatten() {
        if Instant::now() >= deadline {
            return false;
        }
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_dir() {
            if !walk(root, &path, deadline, out) {
                return false;
            }
        } else if file_type.is_file()
            && let Ok(relative) = path.strip_prefix(root)
            && let Some(relative) = relative.to_str()
        {
            out.push(relative.replace(std::path::MAIN_SEPARATOR, "/"));
        }
    }
    true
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

fn scan_file(
    root: &Path,
    path: &str,
    query: &QueryTerms,
    index: &SymbolIndex,
    deadline: Instant,
) -> Scan {
    if Instant::now() >= deadline {
        return Scan::OutOfBudget;
    }
    let full = root.join(path);
    // symlink_metadata: a symlink is never followed out of the repository.
    let Ok(metadata) = full.symlink_metadata() else {
        return Scan::Unavailable;
    };
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Scan::Skipped;
    }
    let Ok(bytes) = std::fs::read(&full) else {
        return Scan::Unavailable;
    };
    if bytes[..bytes.len().min(8_192)].contains(&0) {
        return Scan::Skipped;
    }
    let text = String::from_utf8_lossy(&bytes);
    let classified = path_role::classify(path);
    let role = if classified.role == PathRole::Source && path_role::has_generated_header(&text) {
        PathRole::Generated
    } else if classified.role == PathRole::Other && text.starts_with("#!") {
        // An extensionless executable script (a Git hook, a `bin/` tool)
        // is source code; its interpreter line says so.
        PathRole::Source
    } else {
        classified.role
    };
    let mut file = ScannedFile {
        path: path.to_string(),
        role,
        retired: classified.retired,
        tf: vec![[0; 2]; query.terms.len()],
        tokens: [0; 2],
        lines: Vec::new(),
        definitions: Vec::new(),
        phrase_tf: Vec::new(),
    };
    // ASCII lowercasing keeps byte offsets, so line slices of `lowered` line
    // up with the original lines.
    let lowered = text.to_ascii_lowercase();
    file.phrase_tf = query
        .phrases
        .iter()
        .map(|phrase| quoted_phrase::occurrences(&lowered, phrase))
        .collect();
    // Most files hold no request term at all: one substring pass each
    // settles that without per-line match work. Such a file still counts
    // toward the collection's average field lengths (see `rank`), so its
    // tokens are counted.
    if !query
        .terms
        .iter()
        .any(|term| may_contain(&lowered, &term.stem))
    {
        for raw in text.split_inclusive('\n') {
            let (line, comment) = searched_line(raw);
            file.tokens[usize::from(comment)] += token_count(line);
        }
        return Scan::Searched(Box::new(file));
    }
    // Line table: start offset, end of the searched prefix, comment flag.
    let mut table = Vec::new();
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        let (line, comment) = searched_line(raw);
        file.tokens[usize::from(comment)] += token_count(line);
        table.push((offset, offset + line.len(), comment));
        offset += raw.len();
    }
    // One whole-text pass per term; occurrences come in ascending order, so
    // the line cursor only moves forward.
    let mut masks = vec![0u32; table.len()];
    for (bit, term) in query.terms.iter().enumerate() {
        let mut index = 0;
        let mut counted = (usize::MAX, 0u32);
        for at in boundary_matches(&text, &lowered, &term.stem) {
            while index + 1 < table.len() && table[index + 1].0 <= at {
                index += 1;
            }
            let (_, end, comment) = table[index];
            if at >= end {
                continue;
            }
            if counted.0 != index {
                counted = (index, 0);
            }
            if counted.1 >= MAX_MATCHES_PER_LINE {
                continue;
            }
            counted.1 += 1;
            masks[index] |= 1 << bit;
            file.tf[bit][usize::from(comment)] += 1;
        }
    }
    for (index, &mask) in masks.iter().enumerate() {
        if mask == 0 {
            continue;
        }
        if file.lines.len() >= MAX_MATCHED_LINES {
            break;
        }
        let (start, end, _) = table[index];
        let line = &text[start..end];
        file.lines.push(MatchedLine {
            line: index as u32 + 1,
            mask,
            definition: is_definition_line(line),
            import: is_import_line(line),
        });
    }
    if !file.lines.is_empty() && symbol_index::supports(path) {
        file.definitions = index.definitions(path, Stamp::of(&metadata), &text);
    }
    Scan::Searched(Box::new(file))
}

/// The searched prefix of one raw line (without its line ending) and
/// whether it is a comment line.
fn searched_line(raw: &str) -> (&str, bool) {
    let line = truncate_at_char(raw.trim_end_matches(['\n', '\r']), MAX_LINE_BYTES);
    (line, is_comment_line(line))
}

fn truncate_at_char(line: &str, max: usize) -> &str {
    if line.len() <= max {
        return line;
    }
    let mut end = max;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    &line[..end]
}

fn is_definition_line(line: &str) -> bool {
    symbol_index::line_definition(line).is_some()
}

/// A line that imports or includes another module in a widely used syntax.
fn is_import_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    [
        "import ", "from ", "use ", "#include", "#import", "using ", "require ", "require(",
    ]
    .iter()
    .any(|prefix| trimmed.starts_with(prefix))
        || (trimmed.starts_with("export ") && trimmed.contains(" from "))
}

/// A line that is only a comment in a widely used comment syntax (`//`,
/// `/*`, `*`, `#`, `--`, `;`, `<!--`, docstring quotes). `#` followed by a
/// word or `[` is a preprocessor directive or an attribute, not a comment.
fn is_comment_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed.strip_prefix('#') {
        return !rest.starts_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '[');
    }
    ["//", "/*", "*", "--", ";", "<!--", "\"\"\"", "'''"]
        .iter()
        .any(|marker| trimmed.starts_with(marker))
}

// ── ranking ─────────────────────────────────────────────────────────────

fn mask_weight(mask: u32, idf: &[f64]) -> f64 {
    idf.iter()
        .enumerate()
        .filter(|(bit, _)| mask & (1 << bit) != 0)
        .map(|(_, weight)| weight)
        .sum()
}

/// Lowercase parts of the file name (without extensions) and of the
/// directory names.
fn path_parts(path: &str) -> (Vec<String>, Vec<String>) {
    let (dirs, name) = path.rsplit_once('/').unwrap_or(("", path));
    let name = name.split('.').next().unwrap_or(name);
    let dir_parts = dirs
        .split('/')
        .flat_map(split_identifier)
        .collect::<Vec<_>>();
    (split_identifier(name), dir_parts)
}

fn part_matches(part: &str, stem_of_term: &str) -> bool {
    token_matches(part, stem_of_term)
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

fn best_symbol<'a>(
    definitions: &'a [Definition],
    query: &QueryTerms,
    idf: &[f64],
) -> Option<SymbolMatch<'a>> {
    let mut best: Option<SymbolMatch<'a>> = None;
    for definition in definitions {
        let parts = split_identifier(&definition.name);
        if parts.is_empty() {
            continue;
        }
        let joined = parts.concat();
        let mut mask = 0u32;
        let mut matched_parts = 0usize;
        for part in &parts {
            let mut hit = false;
            for (bit, term) in query.terms.iter().enumerate() {
                if part_matches(part, &term.stem) {
                    mask |= 1 << bit;
                    hit = true;
                }
            }
            matched_parts += usize::from(hit);
        }
        if mask == 0 {
            continue;
        }
        let weight = mask_weight(mask, idf);
        let part_coverage = matched_parts as f64 / parts.len() as f64;
        let exact = query.compounds.contains(&joined)
            || (parts.len() == 1 && query.terms.iter().any(|term| term.text == joined));
        let mut score = if exact && parts.len() > 1 {
            weight * 2.5 + 0.5 * parts.len() as f64
        } else if mask.count_ones() >= 2 && part_coverage >= 0.5 {
            weight * part_coverage * 1.5
        } else if exact || part_coverage >= 1.0 {
            weight * 0.6
        } else {
            0.0
        };
        if definition.kind == "variable" {
            score *= 0.5;
        }
        if score > best.as_ref().map_or(0.0, |best| best.score) {
            best = Some(SymbolMatch {
                definition,
                score,
                exact,
            });
        }
    }
    best
}

/// Best proximity window: the densest run of `WINDOW_LINES` lines by the
/// idf weight of the distinct terms it contains. Import lines are skipped:
/// a block of imports names many terms without implementing any.
fn best_window(lines: &[MatchedLine], idf: &[f64]) -> Option<(u32, u32, u32, f64)> {
    let lines = lines.iter().filter(|line| !line.import).collect::<Vec<_>>();
    let mut best: Option<(u32, u32, u32, f64)> = None;
    for (start_index, first) in lines.iter().enumerate() {
        let mut mask = 0u32;
        let mut last = first.line;
        for line in lines[start_index..]
            .iter()
            .take_while(|line| line.line < first.line + WINDOW_LINES)
        {
            mask |= line.mask;
            last = line.line;
        }
        let bonus = if lines[start_index].definition {
            1.1
        } else {
            1.0
        };
        let score = mask_weight(mask, idf) * bonus;
        if score > best.map_or(0.0, |best| best.3) {
            best = Some((first.line, last, mask, score));
        }
    }
    best
}

/// The BM25F document for one scanned file. Its terms are the request
/// terms followed by the request's compounds (`loadtoken`), which only the
/// symbol field can hold: a definition named exactly like a compound is a
/// phrase match, weighted by how rare that definition is in the corpus.
///
/// `None` for a file that matches no term in any field: it only counts
/// toward the corpus size.
fn document(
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
fn field_lengths(file: &ScannedFile) -> [f64; bm25f::FIELD_COUNT] {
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

/// Lines a one-line (keyword-found) definition is taken to span when no
/// later definition bounds it.
const PASSAGE_FALLBACK_LINES: u32 = 60;

/// Share of the best coverage within which a shorter passage is preferred.
const PASSAGE_NEAR_BEST: f64 = 0.9;
/// Passages reported per file.
const MAX_PASSAGES: usize = 2;

/// The definitions whose name and body cover the most of the request.
///
/// A passage's coverage is the idf weight of the distinct request terms on
/// its matched lines, with terms its name matches counted twice (the name
/// says what the passage is about). An enclosing class covers everything its
/// methods do, so among passages within [`PASSAGE_NEAR_BEST`] of the best
/// coverage the shortest wins: the innermost definition that still holds
/// the request. The next passage is chosen the same way among those that do
/// not overlap one already chosen. A one-line definition (found by keyword,
/// without a parser) spans until the next definition, the end of its
/// enclosing definition, or [`PASSAGE_FALLBACK_LINES`], whichever is first.
fn best_passages<'a>(
    file: &'a ScannedFile,
    query: &QueryTerms,
    idf: &[f64],
) -> Vec<(&'a Definition, u32)> {
    let definitions = &file.definitions;
    if definitions.is_empty() || file.lines.is_empty() {
        return Vec::new();
    }
    let mut candidates = Vec::new();
    for (index, definition) in definitions.iter().enumerate() {
        let start = definition.start_line;
        let end = if definition.end_line > start {
            definition.end_line
        } else {
            let bound = definitions
                .iter()
                .filter(|outer| outer.start_line <= start && outer.end_line > start)
                .map(|outer| outer.end_line)
                .min()
                .unwrap_or(start + PASSAGE_FALLBACK_LINES);
            definitions[index + 1..]
                .iter()
                .map(|next| next.start_line)
                .find(|&line| line > start)
                .map_or(bound, |line| line - 1)
                .min(bound)
        };
        let from = file.lines.partition_point(|line| line.line < start);
        let body = file.lines[from..]
            .iter()
            .take_while(|line| line.line <= end)
            .fold(0u32, |mask, line| mask | line.mask);
        let parts = split_identifier(&definition.name);
        let name = query
            .terms
            .iter()
            .enumerate()
            .filter(|(_, term)| parts.iter().any(|part| part_matches(part, &term.stem)))
            .fold(0u32, |mask, (bit, _)| mask | (1 << bit));
        let coverage = mask_weight(body | name, idf) + mask_weight(name, idf);
        if coverage > 0.0 {
            candidates.push((definition, start, end, coverage));
        }
    }
    let mut chosen: Vec<(&Definition, u32, u32)> = Vec::new();
    while chosen.len() < MAX_PASSAGES {
        let open = candidates
            .iter()
            .filter(|(_, start, end, _)| {
                chosen
                    .iter()
                    .all(|(_, taken_start, taken_end)| end < taken_start || start > taken_end)
            })
            .collect::<Vec<_>>();
        let Some(best) = open.iter().map(|candidate| candidate.3).reduce(f64::max) else {
            break;
        };
        let pick = open
            .iter()
            .filter(|candidate| candidate.3 >= best * PASSAGE_NEAR_BEST)
            .min_by(|a, b| {
                (a.2 - a.1)
                    .cmp(&(b.2 - b.1))
                    .then_with(|| b.3.total_cmp(&a.3))
                    .then_with(|| a.1.cmp(&b.1))
            })
            .copied();
        let Some(&(definition, start, end, _)) = pick else {
            break;
        };
        chosen.push((definition, start, end));
    }
    chosen
        .into_iter()
        .map(|(definition, _, end)| (definition, end))
        .collect()
}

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

impl<'a> LineRef<'a> {
    fn definition(def: &'a Definition, end_line: u32) -> Self {
        Self::Definition {
            line: def.start_line,
            end_line,
            symbol: &def.name,
            symbol_kind: &def.kind,
        }
    }

    fn covers(&self, location: u32) -> bool {
        let (start, end) = match *self {
            Self::Definition { line, end_line, .. }
            | Self::Match {
                line,
                end_line: Some(end_line),
            } => (line, end_line),
            Self::DefinitionLine { line }
            | Self::Match {
                line,
                end_line: None,
            } => (line, line),
        };
        (start..=end.max(start)).contains(&location)
    }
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

fn rank(
    query: &QueryTerms,
    files: &[ScannedFile],
    max_hits: usize,
) -> (Vec<AnswerItem>, Vec<HitSignal>) {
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
    let wants_tests = query.mentions(&["test", "tests", "testing", "spec", "specs"]);
    let wants_docs = query.mentions(&["doc", "docs", "documentation", "readme", "guide"]);
    let wants_config = query.mentions(&[
        "config",
        "configuration",
        "configured",
        "configure",
        "setting",
        "settings",
    ]);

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
        let role_weight = file.role.weight(wants_tests, wants_docs, wants_config)
            * if file.retired { 0.6 } else { 1.0 };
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
    let items = scored
        .into_iter()
        .take(max_hits)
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
    (items, signals)
}

mod bm25f;
#[cfg(test)]
mod tests;

pub(super) fn document_paths(root: &Path, deadline: Instant, tracked: bool) -> (Vec<String>, bool) {
    match git_listing(root, deadline, None, Some(tracked)) {
        GitListing::Listed(paths, reason) => (paths, reason.is_some()),
        _ => (Vec::new(), true),
    }
}
pub(super) fn knowledge_paths(
    root: &Path,
    deadline: Instant,
    read: Option<&str>,
) -> (Vec<String>, bool) {
    // Ask Git for the literal candidate first. Never open caller-provided
    // paths. Misses can be aliases or IDs, so keep the full discovery path.
    if let Some(path) = read.and_then(|q| q.trim().split('#').next())
        && visible(path)
        && !path.contains('\0')
        && let GitListing::Listed(paths, None) = git_listing(root, deadline, Some(path), None)
        && paths.iter().any(|entry| entry.eq_ignore_ascii_case(path))
    {
        return (paths, false);
    }
    let listing = list_files(root, deadline);
    (listing.paths, listing.incomplete_reason.is_some())
}
