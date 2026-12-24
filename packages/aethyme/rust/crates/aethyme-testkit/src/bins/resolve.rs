//! The build-once, cached resolution behind each binary path.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use super::PREBUILT_BINS_ENV;
use crate::paths::rust_workspace_root;

/// The Cargo target directory, honouring `CARGO_TARGET_DIR`.
pub fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| rust_workspace_root().join("target"))
}

fn built() -> &'static Mutex<HashMap<&'static str, PathBuf>> {
    static BUILT: OnceLock<Mutex<HashMap<&'static str, PathBuf>>> = OnceLock::new();
    BUILT.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Build `name` if needed and return its path.
///
/// Cached per test process, so under `cargo test` a suite with fifty cases
/// pays at most one `cargo build` per bin. Panics — loudly — when the build
/// fails.
pub fn cargo_bin(name: &'static str) -> PathBuf {
    let mut cache = built().lock().expect("testkit bin cache poisoned");
    if let Some(path) = cache.get(name) {
        return path.clone();
    }

    if std::env::var_os(PREBUILT_BINS_ENV).is_some_and(|value| value == "1") {
        let path = target_dir().join("debug").join(name);
        assert!(
            path.is_file(),
            "{PREBUILT_BINS_ENV}=1 but {name} is not built at {}; run `cargo build --bins` first or unset it",
            path.display()
        );
        cache.insert(name, path.clone());
        return path;
    }

    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(["build", "--quiet", "--bin", name])
        .current_dir(rust_workspace_root())
        .output()
        .unwrap_or_else(|error| panic!("spawn cargo build --bin {name}: {error}"));
    assert!(
        output.status.success(),
        "cargo build --bin {name} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let path = target_dir().join("debug").join(name);
    assert!(
        path.is_file(),
        "{name} missing after build: {}",
        path.display()
    );
    cache.insert(name, path.clone());
    path
}
