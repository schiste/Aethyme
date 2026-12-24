//! The repositories the autofix suites patch.

use std::path::{Path, PathBuf};

use super::write;

/// A repo with one fixable item per autofix fixer plus protected paths
/// the safety engine must refuse to patch.
pub fn build_fixable_repo(tmp: &Path) -> PathBuf {
    let repo = tmp.join("autofix-repo");
    write(
        repo.join("src/module.py"),
        "\"\"\"Module purpose.\"\"\"\n\nx = 1\n",
    );
    write(repo.join("docs/page.md"), "[Absolute](/src/module.py)\n");
    write(
        repo.join("ui/Panel.tsx"),
        "import React from 'react';\nexport function Panel() { return <button>Save Changes</button>; }\n",
    );
    write(repo.join("package.json"), "{}\n");
    write(repo.join("Cargo.lock"), "# lock\n");
    write(
        repo.join("node_modules/pkg/index.js"),
        "module.exports = 1;\n",
    );
    repo
}

/// A repo with nothing for autofix to do.
pub fn build_clean_repo(tmp: &Path) -> PathBuf {
    let repo = tmp.join("clean-repo");
    write(repo.join("README.md"), "# Nothing to fix here\n");
    repo
}
