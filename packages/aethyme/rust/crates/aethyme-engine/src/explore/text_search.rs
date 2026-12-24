//! Source-text search via ripgrep — Rust port of
//! `_task_localization_text_items` from cli.py.
//!
//! Strategy: shell out to ripgrep for the heavy lifting (file walking,
//! suffix filtering, gitignore-respecting traversal, multi-pattern match)
//! and do the scoring + ranking in Rust. Ripgrep at 161ms on Mockup for a
//! single term means the whole multi-term pass lands well under 1s — fast
//! enough that we don't need to background it.
//!
//! What we do NOT port from the Python helper (yet, deferred to later
//! sessions): per-line symbol clustering, file-role classification, the
//! elaborate `_text_candidate_score` weighting heuristic. This port is a
//! correct-but-simpler version: per-file hit count × distinct term
//! coverage, with a cap on the line-ref preview list to keep the
//! response token-cheap.

use std::ffi::OsStr;
use std::path::Path;

use super::AnswerItem;

mod ripgrep;
use ripgrep::{record_text_line, source_text_files_with_ripgrep};

const RIPGREP_BIN: &str = "rg";
const SOURCE_TEXT_FILE_SIZE_CAP_BYTES: u64 = 750_000;

#[derive(Debug, Clone)]
struct TextHit {
    path: String,
    matched_terms: std::collections::BTreeSet<String>,
    hit_count: usize,
    line_refs: Vec<TextLineRef>,
}

#[derive(Debug, Clone)]
struct TextLineRef {
    line: u64,
    text: String,
    matched_terms: Vec<String>,
}

/// Walk the repo with ripgrep across all terms in one pass, score each
/// matching file by hit count × distinct-term coverage, return up to
/// `max_files` candidates.
pub(super) fn source_text_files(
    repo: &Path,
    terms: &[String],
    max_files: usize,
    max_line_refs: usize,
) -> Vec<AnswerItem> {
    source_text_files_with_ripgrep(
        repo,
        terms,
        max_files,
        max_line_refs,
        OsStr::new(RIPGREP_BIN),
    )
}

fn native_text_hits(repo: &Path, terms: &[String]) -> std::collections::BTreeMap<String, TextHit> {
    let mut hits_by_file = std::collections::BTreeMap::new();
    let Ok(snapshot) = crate::repo::discover_repo(repo) else {
        return hits_by_file;
    };
    let lowered_terms: Vec<String> = terms.iter().map(|term| term.to_ascii_lowercase()).collect();

    for file in snapshot.files {
        if file.size_bytes > SOURCE_TEXT_FILE_SIZE_CAP_BYTES {
            continue;
        }
        let Ok(contents) = std::fs::read_to_string(repo.join(&file.path)) else {
            continue;
        };
        for (index, line) in contents.lines().enumerate() {
            record_text_line(
                &file.path,
                index as u64 + 1,
                line,
                &lowered_terms,
                &mut hits_by_file,
            );
        }
    }

    hits_by_file
}

/// Coarse file-class ranking for source-text matches. Higher is better.
///
/// The query "find logic" matches lots of locale JSON files because every
/// translated string contains "logic". Without a class signal, those
/// files swamp `answer[]`. We rank executable source highest, then docs,
/// then changelogs/data lowest. Inside a class, finer ranking falls back
/// to term coverage and hit count.
///
/// This is intentionally simpler than the Python helper's weighting (which
/// combines file role, path patterns, enclosing-symbol presence, etc).
/// Captures the 80% case at 20% of the code.
fn suffix_class_rank(path: &str) -> i32 {
    let lower = path.to_ascii_lowercase();
    // Strong demote: locale/translation files. The `/locales/` segment is
    // the canonical pattern across most monorepos.
    if lower.contains("/locales/")
        || lower.contains("/locale/")
        || lower.contains("/i18n/")
        || lower.contains("/translations/")
    {
        return 0;
    }
    // Top-level data / metadata files. Match common request terms but
    // rarely the actual answer.
    let basename = lower.rsplit('/').next().unwrap_or(&lower);
    if basename == "changelog.md"
        || basename == "history.md"
        || basename == "package-lock.json"
        || basename == "yarn.lock"
        || basename == "pnpm-lock.yaml"
    {
        return 1;
    }
    // Test-file demote MUST be checked BEFORE the source-code arm —
    // a test file in a source language (test_foo.py, auth.spec.ts)
    // would otherwise hit the rank-5 source arm and ignore the
    // "tests rank slightly lower" intent.
    let is_test = lower.contains("/tests/")
        || lower.contains("/test/")
        || lower.contains(".test.")
        || lower.contains(".spec.")
        || lower.contains("_test.");
    let suffix = lower.rsplit('.').next().unwrap_or("");
    let is_source = matches!(
        suffix,
        "rs" | "py"
            | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "go"
            | "java"
            | "kt"
            | "swift"
            | "rb"
            | "php"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "cs"
            | "mjs"
            | "cjs"
            | "vue"
            | "svelte"
    );
    if is_source && is_test {
        return 4;
    }
    if is_source {
        return 5;
    }
    if is_test {
        // Non-source test fixture (.json, .yaml, etc) — weaker than
        // tests in source languages but still has signal.
        return 3;
    }
    match suffix {
        "md" | "rst" | "adoc" | "txt" => 3,
        "yml" | "yaml" | "toml" | "ini" | "conf" | "config" => 2,
        // Generic JSON / data — common text matches but weak signal.
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    //! Regression tests for `suffix_class_rank` — moved here from
    //! explore.rs alongside the function in the 2026-05-08 split.

    use super::{source_text_files_with_ripgrep, suffix_class_rank};
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn suffix_class_rank_demotes_source_language_tests() {
        // Source-language test files should rank BELOW non-test source
        // (4 vs 5). Pre-bugfix, the test arm was unreachable for these.
        assert!(suffix_class_rank("src/auth.rs") > suffix_class_rank("tests/auth_test.rs"));
        assert!(
            suffix_class_rank("backend/grader.py")
                > suffix_class_rank("backend/tests/test_grader.py")
        );
        assert!(
            suffix_class_rank("packages/auth/src/login.ts")
                > suffix_class_rank("packages/auth/src/login.test.ts")
        );
    }

    #[test]
    fn suffix_class_rank_orders_categories_correctly() {
        let source = suffix_class_rank("src/foo.rs");
        let test = suffix_class_rank("tests/foo_test.rs");
        let docs = suffix_class_rank("README.md");
        let config = suffix_class_rank("config.yml");
        let data = suffix_class_rank("data/users.json");
        let locale = suffix_class_rank("packages/app/locales/en.json");
        let lockfile = suffix_class_rank("package-lock.json");
        assert!(source > test);
        assert!(test > docs);
        assert!(docs > config);
        assert!(config > data);
        assert!(data >= lockfile);
        assert!(lockfile > locale);
    }

    #[test]
    fn source_text_files_falls_back_when_ripgrep_is_unavailable() {
        let repo = temp_repo("aethyme-source-text-native-fallback");
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(
            repo.join("src/auth.rs"),
            "fn authenticate(request: Request) { let token = request.token(); }\n",
        )
        .unwrap();
        let missing_ripgrep = repo.join("definitely-missing-ripgrep");

        let items = source_text_files_with_ripgrep(
            &repo,
            &["authenticate".to_string(), "token".to_string()],
            2,
            2,
            missing_ripgrep.as_os_str(),
        );
        let _ = fs::remove_dir_all(&repo);

        assert_eq!(items.len(), 1, "native fallback should preserve the hit");
        assert_eq!(items[0].path.as_deref(), Some("src/auth.rs"));
        assert_eq!(
            items[0].evidence["matched_terms"],
            serde_json::json!(["authenticate", "token"])
        );
    }

    #[cfg(unix)]
    /// A stand-in for `rg` that prints `output` and exits with `code`.
    fn fake_ripgrep(dir: &std::path::Path, output: &str, code: i32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let answer = dir.join("answer");
        fs::write(&answer, output).unwrap();
        let script = dir.join("rg");
        fs::write(
            &script,
            format!("#!/bin/sh\ncat '{}'\nexit {code}\n", answer.display()),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    #[cfg(unix)]
    fn terms(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    #[cfg(unix)]
    #[test]
    fn ripgrep_matches_are_ranked_by_file_class_terms_and_hits() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let at = |rest: &str| format!("{}/{rest}\n", repo.display());
        let long = "token ".repeat(60);
        let output = [
            at("locales/en.json"),
            at("src/one.rs:1:only token here"),
            at("src/all.rs:2:  token request "),
            at("src/all.rs:9:token request login"),
            at(&format!("src/two.rs:4:{long}request")),
            at("src/unmatched.rs:5:nothing"),
            at("src/bad.rs:x:token"),
            "elsewhere/outside.rs:7:token\n".to_string(),
        ]
        .concat();
        let rg = fake_ripgrep(dir.path(), &output, 0);
        let words = terms(&["token", "request", "login"]);
        let items = source_text_files_with_ripgrep(&repo, &words, 9, 1, rg.as_os_str());

        let found: Vec<(&str, f64)> = items
            .iter()
            .map(|item| (item.target.as_str(), item.confidence))
            .collect();
        assert_eq!(
            found,
            [
                ("src/all.rs", 0.84),
                ("src/two.rs", 0.78),
                ("elsewhere/outside.rs", 0.70),
                ("src/one.rs", 0.70),
            ]
        );
        // The line with the most terms is kept, and long lines are cut.
        assert_eq!(items[0].evidence["hit_count"], 2);
        assert_eq!(items[0].evidence["line_refs"][0]["line"], 9);
        let cut = items[1].evidence["line_refs"][0]["text"].as_str().unwrap();
        assert_eq!(cut.chars().count(), 220);
        let first = source_text_files_with_ripgrep(&repo, &words, 1, 1, rg.as_os_str());
        assert_eq!(first.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn ripgrep_finding_nothing_is_not_a_reason_to_search_again() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.rs"), "fn token() {}\n").unwrap();
        let words = terms(&["token"]);
        let none = fake_ripgrep(dir.path(), "", 1);
        assert!(
            source_text_files_with_ripgrep(dir.path(), &words, 5, 5, none.as_os_str()).is_empty()
        );
        // Any other failure falls back to reading the files.
        let broken = fake_ripgrep(dir.path(), "", 2);
        let items = source_text_files_with_ripgrep(dir.path(), &words, 5, 5, broken.as_os_str());
        assert_eq!(items[0].path.as_deref(), Some("a.rs"));
        assert!(
            source_text_files_with_ripgrep(dir.path(), &[], 5, 5, broken.as_os_str()).is_empty()
        );
        assert!(
            source_text_files_with_ripgrep(dir.path(), &words, 0, 5, broken.as_os_str()).is_empty()
        );
    }

    fn temp_repo(prefix: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let repo = std::env::temp_dir().join(format!("{prefix}-{unique}"));
        fs::create_dir_all(&repo).unwrap();
        repo
    }
}
