//! The pinned known-good digest of the flight semantics' build outputs.
//!
//! After every trusted build the broker holds the digest of `.lake`
//! (`semantics_digest`). The first one is pinned in
//! `<main>/.aethyme/proof-projects/flight/semantics.pin.json`, keyed by the
//! semantics revision (the git revision of its directory when it is a
//! repository) and its Lean toolchain. A later session's before-snapshot must
//! equal the pin while the key is unchanged: output that moved between
//! sessions was not written by the broker's build. A new key (a new semantics
//! revision) is re-pinned, but only from the broker's own build.
//!
//! A mismatch, or a session whose outputs moved, sets `tainted`. Flight
//! sessions of every project are then refused (`semantics_tainted`) until
//! `proof project flight repin-semantics` rebuilds clean and re-pins.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const PIN_SCHEMA: &str = "aethyme.proof-semantics-pin/v1";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SemanticsPin {
    pub schema: String,
    /// Git revision of the semantics directory; `None` when it is no repository.
    pub revision: Option<String>,
    /// Contents of its `lean-toolchain`.
    pub toolchain: Option<String>,
    pub digest: String,
    pub pinned_at: String,
    /// Why flight sessions are blocked; `None` when they are not.
    pub tainted: Option<String>,
}

fn path(main_root: &Path) -> PathBuf {
    main_root
        .join(super::project_dir::PROJECTS_DIR)
        .join("flight/semantics.pin.json")
}

/// The pin; absent or unreadable is "no pin yet".
pub fn load(main_root: &Path) -> Option<SemanticsPin> {
    let bytes = std::fs::read(path(main_root)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn save(main_root: &Path, pin: &SemanticsPin) -> Result<(), String> {
    let target = path(main_root);
    let temporary = target.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(pin).map_err(|error| error.to_string())?;
    target
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&temporary, bytes))
        .and_then(|()| std::fs::rename(&temporary, &target))
        .map_err(|error| format!("cannot record the semantics pin: {error}"))
}

/// Block flight sessions for `reason`, keeping the pinned digest as it was.
pub fn taint(main_root: &Path, reason: &str) -> Result<(), String> {
    let mut pin = load(main_root).unwrap_or_default();
    pin.schema = PIN_SCHEMA.into();
    pin.tainted = Some(reason.into());
    save(main_root, &pin)
}

/// The key of the semantics now: its git revision and toolchain.
pub fn key(semantics: &Path) -> (Option<String>, Option<String>) {
    let revision = std::process::Command::new("git")
        .arg("-C")
        .arg(semantics)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string());
    let toolchain = std::fs::read_to_string(semantics.join("lean-toolchain"))
        .ok()
        .map(|text| text.trim().to_string());
    (revision, toolchain)
}
