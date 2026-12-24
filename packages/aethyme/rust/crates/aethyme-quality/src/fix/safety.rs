//! Safety engine for the autofixers (port of
//! `src/autofixers/safety.py`).
//!
//! This is the highest-stakes module in the retirement: it decides
//! which files the fixers may rewrite and which changes escalate to
//! requiring human approval. Every pattern list, every ordering of the
//! checks, and every escalation rule is preserved verbatim — including
//! the ones a redesign would question (see the notes on
//! `assess_risk` and `validate_changes`).

use regex::Regex;
#[cfg(test)]
#[cfg(test)]
use std::path::Path;

mod assess;
mod engine;
mod generated;
mod patterns;
pub use patterns::{
    BUILD_DIRS, GENERATED_HEADERS, GENERATED_PATTERNS, HIGH_RISK_PATTERNS, LOCK_FILES,
    MEDIUM_RISK_PATTERNS,
};
use patterns::{compile_all, read_header_lines};

/// Risk levels for autofix operations. String values match the Python
/// `Enum` values (they reach stdout and the PR body).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

impl RiskLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            RiskLevel::Low => "low",
            RiskLevel::Medium => "medium",
            RiskLevel::High => "high",
        }
    }
}

/// Statistics about a proposed content change (Python `ValidationStats`).
/// The counts are CHARACTER deltas — `size_change_bytes` is named for
/// bytes but computed with `len(str)`, so the name is preserved and the
/// arithmetic is code points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationStats {
    pub original_lines: i64,
    pub new_lines: i64,
    pub lines_added: i64,
    pub size_change_bytes: i64,
}

/// Validation output for a proposed change (Python `ValidationResult`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationResult {
    pub safe: bool,
    pub warnings: Vec<String>,
    pub stats: ValidationStats,
}

/// Detect generated files that must not be modified.
pub struct GeneratedFileDetector {
    compiled_patterns: Vec<Regex>,
    compiled_headers: Vec<Regex>,
    build_dirs: Vec<&'static str>,
}

/// Assess risk and validate autofix changes.
pub struct SafetyEngine {
    pub detector: GeneratedFileDetector,
    high_risk: Vec<Regex>,
    medium_risk: Vec<Regex>,
    important_patterns: Vec<(Regex, &'static str)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testsupport::tmpdir;
    use std::fs;
    use std::path::PathBuf;

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }

    // ── GeneratedFileDetector ────────────────────────────────────────
    // Translations of tests/autofixers/test_safety.py, plus the cases
    // the Python suite never covered (every lock file, every build dir,
    // every generated pattern, every header marker).

    #[test]
    fn detects_every_lock_file() {
        let tmp = tmpdir("safety-locks");
        let detector = GeneratedFileDetector::new();
        for name in LOCK_FILES {
            let path = tmp.join(name);
            touch(&path);
            assert!(
                detector.is_generated(&path),
                "lock file {name} not detected"
            );
        }
        // Same stem, different name → not a lock file.
        let path = tmp.join("package-lock.jsonx");
        touch(&path);
        assert!(!detector.is_generated(&path));
    }

    #[test]
    fn detects_every_build_directory() {
        let tmp = tmpdir("safety-builddirs");
        let detector = GeneratedFileDetector::new();
        for dir in BUILD_DIRS {
            let path = tmp.join(dir).join("pkg").join("index.js");
            touch(&path);
            assert!(detector.is_generated(&path), "build dir {dir} not detected");
        }
    }

    #[test]
    fn detects_every_generated_path_pattern() {
        let tmp = tmpdir("safety-patterns");
        let detector = GeneratedFileDetector::new();
        for (pattern, sample) in [
            (r"\.generated\.", "schema.generated.ts"),
            (r"\.gen\.", "schema.gen.ts"),
            (r"\.g\.", "schema.g.dart"),
            (r"\.pb\.", "svc.pb.go"),
            (r"\.pb2\.", "svc.pb2.py"),
            (r"_pb2\.py$", "svc_pb2.py"),
            (r"_pb2_grpc\.py$", "svc_pb2_grpc.py"),
            (r"-generated\.", "api-generated.ts"),
            (r"\.auto\.", "types.auto.ts"),
        ] {
            let path = tmp.join(sample);
            touch(&path);
            assert!(detector.is_generated(&path), "{pattern} via {sample}");
        }
        // Directory-shaped patterns.
        for sample in ["generated/client.py", "__generated__/client.py"] {
            let path = tmp.join(sample);
            touch(&path);
            assert!(detector.is_generated(&path), "{sample}");
        }
        // Case-insensitivity (re.IGNORECASE on every pattern).
        let path = tmp.join("Schema.GENERATED.ts");
        touch(&path);
        assert!(detector.is_generated(&path));
    }

    #[test]
    fn detects_every_generated_header_marker() {
        let tmp = tmpdir("safety-headers");
        let detector = GeneratedFileDetector::new();
        for marker in GENERATED_HEADERS {
            let path = tmp.join("marker.ts");
            fs::write(&path, format!("// {marker}\n\ncode here")).unwrap();
            assert!(detector.is_generated(&path), "header {marker} not detected");
        }
        // Case-insensitive, and matched anywhere in the first 10 lines.
        let path = tmp.join("marker.ts");
        fs::write(&path, "1\n2\n3\n4\n5\n6\n7\n8\n9\n// DO NOT EDIT\n").unwrap();
        assert!(detector.is_generated(&path));
    }

    #[test]
    fn header_scan_stops_after_ten_lines() {
        let tmp = tmpdir("safety-header-window");
        let detector = GeneratedFileDetector::new();
        let path = tmp.join("late.ts");
        // Marker on line 11 — outside the window Python reads.
        let mut content = String::new();
        for i in 1..=10 {
            content.push_str(&format!("// line {i}\n"));
        }
        content.push_str("// @generated\n");
        fs::write(&path, &content).unwrap();
        assert!(!detector.is_generated(&path));

        // Marker on line 10 — inside the window.
        let path = tmp.join("late10.ts");
        let mut content = String::new();
        for i in 1..=9 {
            content.push_str(&format!("// line {i}\n"));
        }
        content.push_str("// @generated\n");
        fs::write(&path, &content).unwrap();
        assert!(detector.is_generated(&path));
    }

    #[test]
    fn header_scan_handles_crlf_and_invalid_bytes() {
        let tmp = tmpdir("safety-header-bytes");
        let detector = GeneratedFileDetector::new();
        let path = tmp.join("crlf.ts");
        fs::write(&path, b"// a\r\n// b\r\n// @generated\r\n").unwrap();
        assert!(detector.is_generated(&path));

        // errors="ignore" drops the invalid byte rather than failing.
        let path = tmp.join("binaryish.ts");
        let mut bytes = b"// \xff@generated\n".to_vec();
        bytes.extend_from_slice(b"more\n");
        fs::write(&path, &bytes).unwrap();
        assert!(detector.is_generated(&path));

        // A lone \r terminates a line the same way.
        let path = tmp.join("cr.ts");
        fs::write(&path, b"a\rb\rc\r// @generated\r").unwrap();
        assert!(detector.is_generated(&path));
    }

    #[test]
    fn does_not_detect_normal_files() {
        let tmp = tmpdir("safety-normal");
        let detector = GeneratedFileDetector::new();
        let path = tmp.join("component.tsx");
        fs::write(&path, "import React from 'react';").unwrap();
        assert!(!detector.is_generated(&path));
    }

    #[test]
    fn nonexistent_paths_skip_the_header_read() {
        let detector = GeneratedFileDetector::new();
        // No file on disk: name/parts/pattern checks still apply, the
        // header read does not (Python guards with `is_file()`).
        assert!(!detector.is_generated(Path::new("/nope/does/not/exist.md")));
        assert!(detector.is_generated(Path::new("/nope/poetry.lock")));
        assert!(detector.is_generated(Path::new("/nope/a.gen.ts")));
    }

    #[test]
    fn filters_safe_files() {
        let tmp = tmpdir("safety-filter");
        let detector = GeneratedFileDetector::new();
        let normal = tmp.join("normal.py");
        let generated = tmp.join("generated.gen.py");
        let lock = tmp.join("poetry.lock");
        for p in [&normal, &generated, &lock] {
            touch(p);
        }
        let files: Vec<PathBuf> = vec![normal.clone(), generated, lock];
        let safe = detector.get_safe_files(&files);
        assert_eq!(safe.len(), 1);
        assert_eq!(safe[0], &normal);
    }

    // ── SafetyEngine risk assessment ─────────────────────────────────

    #[test]
    fn assess_low_risk_docs() {
        let tmp = tmpdir("risk-docs");
        let engine = SafetyEngine::new();
        let path = tmp.join("README.md");
        touch(&path);
        assert_eq!(
            engine.assess_risk(&path, "docs_regen").unwrap(),
            RiskLevel::Low
        );
    }

    #[test]
    fn every_high_risk_pattern_escalates() {
        let tmp = tmpdir("risk-high");
        let engine = SafetyEngine::new();
        for sample in [
            ".env",
            ".env.production",
            "config/production/app.yml",
            "config/prod/app.yml",
            "secrets/token.txt",
            "credentials.json",
            "server.key",
            "server.pem",
            "cert.p12",
            "cert.pfx",
            "package.json",
            "pyproject.toml",
            "Cargo.toml",
            "go.mod",
            "pom.xml",
            "build.gradle",
            "Gemfile",
            "composer.json",
        ] {
            let path = tmp.join(sample);
            touch(&path);
            assert_eq!(
                engine.assess_risk(&path, "docs_regen").unwrap(),
                RiskLevel::High,
                "{sample} should be high risk even for a low-risk fix type"
            );
        }
    }

    #[test]
    fn every_medium_risk_pattern_escalates() {
        let tmp = tmpdir("risk-medium");
        let engine = SafetyEngine::new();
        for sample in [
            "migrations/0001_init.py",
            "schema.sql",
            "database.yml",
            "routes.py",
            "router.ts",
            "app.route.ts",
            "api/handler.py",
            "widget.test.ts",
            "widget.spec.ts",
            "tests/helper.py",
            "test/helper.py",
            "test_component.py",
            "component_test.py",
        ] {
            let path = tmp.join(sample);
            touch(&path);
            assert_eq!(
                engine.assess_risk(&path, "docs_regen").unwrap(),
                RiskLevel::Medium,
                "{sample} should be medium risk even for a low-risk fix type"
            );
        }
    }

    #[test]
    fn high_risk_wins_over_medium_risk() {
        let tmp = tmpdir("risk-order");
        let engine = SafetyEngine::new();
        // Matches BOTH `api/` (medium) and `package\.json$` (high);
        // the high list is consulted first.
        let path = tmp.join("api").join("package.json");
        touch(&path);
        assert_eq!(
            engine.assess_risk(&path, "docs_regen").unwrap(),
            RiskLevel::High
        );
    }

    #[test]
    fn fix_type_defaults_apply_when_no_pattern_matches() {
        let tmp = tmpdir("risk-fixtype");
        let engine = SafetyEngine::new();
        let path = tmp.join("widget.tsx");
        touch(&path);
        for (fix_type, expected) in [
            ("docs_regen", RiskLevel::Low),
            ("link_fix", RiskLevel::Low),
            ("format_fix", RiskLevel::Low),
            ("selector_insert", RiskLevel::Medium),
            ("i18n_scaffold", RiskLevel::Medium),
            ("any_fix", RiskLevel::Medium),
            ("", RiskLevel::Medium),
        ] {
            assert_eq!(
                engine.assess_risk(&path, fix_type).unwrap(),
                expected,
                "fix type {fix_type}"
            );
        }
    }

    #[test]
    fn rejects_generated_files() {
        let tmp = tmpdir("risk-generated");
        let engine = SafetyEngine::new();
        let path = tmp.join("schema.generated.ts");
        touch(&path);
        let err = engine.assess_risk(&path, "any_fix").unwrap_err();
        assert!(err.starts_with("Cannot modify generated file: "), "{err}");
    }

    #[test]
    fn generated_check_precedes_risk_patterns() {
        let tmp = tmpdir("risk-generated-order");
        let engine = SafetyEngine::new();
        // A lockfile that also matches a high-risk pattern must still
        // raise rather than return High.
        let path = tmp.join("Cargo.lock");
        touch(&path);
        assert!(engine.assess_risk(&path, "format_fix").is_err());
    }

    #[test]
    fn should_skip_generated_file() {
        let tmp = tmpdir("risk-skip");
        let engine = SafetyEngine::new();
        let path = tmp.join("node_modules").join("lib.js");
        touch(&path);
        assert!(engine.should_skip_file(&path));
    }

    #[test]
    fn approval_required_for_medium_and_high() {
        let engine = SafetyEngine::new();
        assert!(engine.get_approval_required(RiskLevel::High));
        assert!(engine.get_approval_required(RiskLevel::Medium));
        assert!(!engine.get_approval_required(RiskLevel::Low));
    }

    #[test]
    fn skipped_patterns_expose_every_list() {
        let engine = SafetyEngine::new();
        let patterns = engine.get_skipped_patterns();
        let names: Vec<&str> = patterns.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            names,
            vec![
                "generated_patterns",
                "lock_files",
                "build_dirs",
                "high_risk_patterns",
                "medium_risk_patterns",
            ]
        );
        let lookup = |key: &str| {
            patterns
                .iter()
                .find(|(n, _)| *n == key)
                .map(|(_, v)| v.len())
                .unwrap()
        };
        // Arities match the Python lists exactly.
        assert_eq!(lookup("generated_patterns"), 11);
        assert_eq!(lookup("lock_files"), 9);
        assert_eq!(lookup("build_dirs"), 16);
        assert_eq!(lookup("high_risk_patterns"), 18);
        assert_eq!(lookup("medium_risk_patterns"), 12);
    }

    // ── SafetyEngine change validation ───────────────────────────────

    #[test]
    fn validates_safe_changes() {
        let engine = SafetyEngine::new();
        let validation =
            engine.validate_changes("line1\nline2\nline3", "line1\nline2 updated\nline3\nline4");
        assert!(validation.safe);
        assert_eq!(validation.stats.lines_added, 1);
        assert_eq!(validation.stats.original_lines, 3);
        assert_eq!(validation.stats.new_lines, 4);
        assert!(validation.warnings.is_empty());
    }

    #[test]
    fn detects_unsafe_deletion() {
        let engine = SafetyEngine::new();
        let validation = engine.validate_changes("def function():\n    pass\n", "");
        assert!(!validation.safe);
        assert_eq!(
            validation.warnings[0],
            "All content removed - blocking change"
        );
        // The reduction warnings still accumulate after the blocker.
        assert!(
            validation
                .warnings
                .iter()
                .any(|w| w == "Reduced function definitions from 1 to 0")
        );
    }

    #[test]
    fn detects_large_size_increase() {
        let engine = SafetyEngine::new();
        let validation = engine.validate_changes("small", &"very large content".repeat(1000));
        assert!(!validation.safe);
        assert_eq!(
            validation.warnings[0],
            "File size doubled - review recommended"
        );
    }

    #[test]
    fn any_content_over_an_empty_original_trips_the_doubling_check() {
        // This is why every newly created FOLDER.md escalates low →
        // medium in PatchGenerator: 0 * 2 == 0, so any output doubles.
        let engine = SafetyEngine::new();
        let validation = engine.validate_changes("", "x");
        assert!(!validation.safe);
        assert_eq!(
            validation.warnings,
            vec!["File size doubled - review recommended"]
        );
        // Exactly-double is NOT a trip (strict `>`).
        let validation = engine.validate_changes("ab", "abcd");
        assert!(validation.safe);
    }

    #[test]
    fn size_comparisons_count_characters_not_bytes() {
        let engine = SafetyEngine::new();
        // 3 chars / 9 bytes → 6 chars is exactly double in chars but
        // far less than double in bytes; must NOT trip.
        let validation = engine.validate_changes("日本語", "日本語日本語");
        assert!(validation.safe);
        assert_eq!(validation.stats.size_change_bytes, 3);
    }

    #[test]
    fn reduction_warnings_never_clear_safe() {
        let engine = SafetyEngine::new();
        let original = "@deco()\ndef a():\n    pass\nclass B:\n    pass\nexport function c() {}\n";
        let new = "def a():\n    pass\n";
        let validation = engine.validate_changes(original, new);
        assert!(validation.safe, "reductions are informational only");
        assert_eq!(
            validation.warnings,
            vec![
                "Reduced decorators from 1 to 0",
                "Reduced class definitions from 1 to 0",
                "Reduced exports from 1 to 0",
            ]
        );
    }

    #[test]
    fn defaults_and_the_high_risk_label() {
        let tmp = tmpdir("safety-defaults");
        assert_eq!(RiskLevel::High.as_str(), "high");
        let path = tmp.join("Cargo.lock");
        touch(&path);
        assert!(GeneratedFileDetector::default().is_generated(&path));
        assert!(
            SafetyEngine::default()
                .assess_risk(&path, "link_fix")
                .is_err()
        );
    }
}
