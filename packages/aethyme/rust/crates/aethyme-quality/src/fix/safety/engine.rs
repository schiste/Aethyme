//! Engine construction and its skip rules.

use super::{
    BUILD_DIRS, GENERATED_PATTERNS, GeneratedFileDetector, HIGH_RISK_PATTERNS, LOCK_FILES,
    MEDIUM_RISK_PATTERNS, SafetyEngine, compile_all,
};
use regex::Regex;
use std::path::Path;

impl Default for SafetyEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl SafetyEngine {
    pub fn new() -> Self {
        SafetyEngine {
            detector: GeneratedFileDetector::new(),
            high_risk: compile_all(&HIGH_RISK_PATTERNS),
            medium_risk: compile_all(&MEDIUM_RISK_PATTERNS),
            important_patterns: vec![
                (Regex::new(r"@[a-zA-Z]+\(").unwrap(), "decorators"),
                (Regex::new(r"def\s+\w+").unwrap(), "function definitions"),
                (Regex::new(r"class\s+\w+").unwrap(), "class definitions"),
                (
                    Regex::new(r"export\s+(default\s+)?(class|function|const)").unwrap(),
                    "exports",
                ),
            ],
        }
    }

    pub fn should_skip_file(&self, file_path: &Path) -> bool {
        self.detector.is_generated(file_path)
    }

    /// Port of `get_skipped_patterns` (the introspection surface).
    pub fn get_skipped_patterns(&self) -> Vec<(&'static str, Vec<&'static str>)> {
        vec![
            ("generated_patterns", GENERATED_PATTERNS.to_vec()),
            ("lock_files", LOCK_FILES.to_vec()),
            ("build_dirs", BUILD_DIRS.to_vec()),
            ("high_risk_patterns", HIGH_RISK_PATTERNS.to_vec()),
            ("medium_risk_patterns", MEDIUM_RISK_PATTERNS.to_vec()),
        ]
    }
}
