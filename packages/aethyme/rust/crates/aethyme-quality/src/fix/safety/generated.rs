//! Detecting generated files.

use super::{
    BUILD_DIRS, GENERATED_HEADERS, GENERATED_PATTERNS, GeneratedFileDetector, LOCK_FILES,
    compile_all, read_header_lines,
};
use std::path::Path;

impl Default for GeneratedFileDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl GeneratedFileDetector {
    pub fn new() -> Self {
        GeneratedFileDetector {
            compiled_patterns: compile_all(&GENERATED_PATTERNS),
            compiled_headers: compile_all(&GENERATED_HEADERS),
            build_dirs: BUILD_DIRS.to_vec(),
        }
    }

    /// Port of `is_generated`, check order preserved: lock-file name,
    /// build-directory component, path pattern, then — only for paths
    /// that exist as files — the first ten lines' header markers.
    pub fn is_generated(&self, file_path: &Path) -> bool {
        let file_str = file_path.to_string_lossy();

        if file_path
            .file_name()
            .is_some_and(|name| LOCK_FILES.iter().any(|lock| name == *lock))
        {
            return true;
        }
        if file_path
            .components()
            .any(|part| self.build_dirs.iter().any(|dir| part.as_os_str() == *dir))
        {
            return true;
        }
        if self
            .compiled_patterns
            .iter()
            .any(|pattern| pattern.is_match(&file_str))
        {
            return true;
        }

        if file_path.is_file() {
            // `except Exception` in the Python: an unreadable header is
            // logged and treated as "not generated".
            if let Some(header) = read_header_lines(file_path, 10)
                && self
                    .compiled_headers
                    .iter()
                    .any(|pattern| pattern.is_match(&header))
            {
                return true;
            }
        }

        false
    }

    /// Port of `get_safe_files`.
    pub fn get_safe_files<'a>(
        &self,
        files: &'a [std::path::PathBuf],
    ) -> Vec<&'a std::path::PathBuf> {
        files
            .iter()
            .filter(|path| !self.is_generated(path))
            .collect()
    }
}
