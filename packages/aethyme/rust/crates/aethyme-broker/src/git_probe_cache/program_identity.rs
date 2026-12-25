//! The key a verdict about a program is stored under.

use super::*;

/// Describe `candidate` for the cache, or `None` when any path on its way to
/// the final file cannot be stat'ed.
pub(crate) fn program_key(candidate: &Path, path_env: Option<&OsStr>) -> Option<ProgramKey> {
    program_key_with(candidate, path_env, &SystemSelectors::current())
}

/// The process-independent inputs [`program_key`] reads, injectable for tests.
#[derive(Debug, Clone, Default)]
pub(crate) struct SystemSelectors {
    pub developer_dir: Option<String>,
    pub xcode_select_link: Option<String>,
    /// Dynamic-loader variables that change what any binary executes, as
    /// name/value, in a fixed order.
    pub loader_env: Vec<(String, String)>,
}

/// Loader variables keyed for every candidate: cheap to read, and each can
/// make an honest binary run other code.
const LOADER_ENV: &[&str] = &[
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "DYLD_FALLBACK_LIBRARY_PATH",
    "DYLD_FRAMEWORK_PATH",
    "DYLD_FALLBACK_FRAMEWORK_PATH",
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "LD_AUDIT",
];

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest as _, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

impl SystemSelectors {
    fn current() -> Self {
        Self {
            developer_dir: std::env::var("DEVELOPER_DIR")
                .ok()
                .filter(|value| !value.is_empty()),
            xcode_select_link: if cfg!(target_os = "macos") {
                std::fs::read_link("/var/db/xcode_select_link")
                    .ok()
                    .map(|path| path.to_string_lossy().into_owned())
            } else {
                None
            },
            loader_env: LOADER_ENV
                .iter()
                .filter_map(|name| {
                    std::env::var_os(name)
                        .map(|value| ((*name).to_string(), value.to_string_lossy().into_owned()))
                })
                .collect(),
        }
    }
}
