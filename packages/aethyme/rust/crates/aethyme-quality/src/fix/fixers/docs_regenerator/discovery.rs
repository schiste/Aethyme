//! Which directories need a folder document.

use super::{CODE_SUFFIXES, DocsRegenerator, FOLDER_DOC_NAME, SKIP_DIRS, read_dir_sorted};
use crate::fix::fixers::base::FixProposal;
use crate::fix::fixers::base::Fixer;
use crate::fix::safety::GeneratedFileDetector;
use crate::walk;
use std::path::PathBuf;

impl DocsRegenerator {
    /// Port of `find_directories_missing_folder_doc`.
    pub fn find_directories_missing_folder_doc(&self) -> Vec<PathBuf> {
        let mut missing = Vec::new();
        for entry in walk::rglob_all(&self.repo_path) {
            // A symlinked directory may lead anywhere; the real one is
            // walked on its own if it is inside the repository.
            if !entry.is_dir || entry.path.is_symlink() {
                continue;
            }
            let dirpath = &entry.path;
            if dirpath
                .components()
                .any(|part| SKIP_DIRS.iter().any(|skip| part.as_os_str() == *skip))
            {
                continue;
            }

            let has_code = read_dir_sorted(dirpath, false).iter().any(|item| {
                item.is_file() && CODE_SUFFIXES.contains(&walk::py_suffix(item).as_str())
            });
            if !has_code {
                continue;
            }

            if !dirpath.join(FOLDER_DOC_NAME).exists() {
                missing.push(dirpath.clone());
            }
        }
        missing
    }

    /// Port of `create_folder_docs`. Every proposal has an EMPTY
    /// original, which is what trips the safety engine's doubling check
    /// and lands these patches at medium risk.
    pub fn create_folder_docs(&self) -> Vec<FixProposal> {
        // The safety engine refuses to write a generated path, so proposing
        // one only produces a patch that can never apply.
        let generated = GeneratedFileDetector::new();
        self.find_directories_missing_folder_doc()
            .into_iter()
            .filter(|directory| !generated.is_generated(&directory.join(FOLDER_DOC_NAME)))
            .map(|directory| {
                let content = self.generate_folder_doc(&directory);
                FixProposal {
                    file_path: directory.join(FOLDER_DOC_NAME),
                    original_content: String::new(),
                    new_content: content,
                    fix_type: self.fix_type().to_string(),
                }
            })
            .collect()
    }
}
