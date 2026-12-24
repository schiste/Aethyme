//! Finding protected routes.

use super::{AbilityCoverageDetector, patterns};
use crate::util::py_strip;
use crate::walk::{read_file_safe, rglob_all, should_skip_file};
use std::path::{Path, PathBuf};

pub(super) struct ProtectedRoute {
    pub(super) file: PathBuf,
    pub(super) line: usize,
    pub(super) content: String,
}

impl AbilityCoverageDetector {
    pub(super) fn find_protected_routes(&self, repo_path: &Path) -> Vec<ProtectedRoute> {
        let patterns = patterns();
        let mut routes = Vec::new();

        for entry in rglob_all(repo_path) {
            // rglob('*.py'): fnmatch NAME filter (see schema_drift's
            // note on the directory-named-x.py edge).
            let is_py = entry
                .path
                .file_name()
                .map(|n| n.to_string_lossy().ends_with(".py"))
                .unwrap_or(false);
            if !is_py {
                continue;
            }
            if should_skip_file(&entry.path) {
                continue;
            }
            let Some(content) = read_file_safe(&entry.path) else {
                continue;
            };
            if content.is_empty() {
                continue;
            }
            for (line_num, line) in content.split('\n').enumerate() {
                let line_num = line_num + 1;
                if patterns.auth.iter().any(|p| p.is_match(line)) {
                    routes.push(ProtectedRoute {
                        file: entry.path.clone(),
                        line: line_num,
                        content: py_strip(line).to_string(),
                    });
                }
            }
        }

        routes
    }
}
