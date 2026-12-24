//! Finding the checkout that holds a directory, and the compiled fallback.

use std::path::{Path, PathBuf};

pub(super) fn find_repo_root(start: &Path) -> Option<PathBuf> {
    start.ancestors().find_map(|candidate| {
        candidate
            .join("packages/aethyme/rust/Cargo.toml")
            .is_file()
            .then(|| candidate.to_path_buf())
    })
}

pub(super) fn compiled_repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .expect("checkout layout: ran out of ancestors")
        .to_path_buf()
}
