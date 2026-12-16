//! The pinned known-good digest of the flight semantics' build outputs.
//!
//! After every trusted build the broker holds the digest of `.lake`
//! (`semantics_digest`). The first one is pinned in
//! `<main>/.aethyme/proof-projects/flight/semantics.pin.json`, keyed by the
//! semantics revision (the git tree hash of the semantics directory itself
//! when it is a repository) and its Lean toolchain. A later session's
//! before-snapshot must equal the pin while the key is unchanged: output that
//! moved between sessions was not written by the broker's build, and the
//! broker does not run a build over it. No pin, or a new key (a new semantics
//! revision), is pinned only after the broker's clean path: delete `.lake`,
//! fetch, build.
//!
//! A mismatch, an unreadable pin file, or a session whose outputs moved sets
//! `tainted`. Flight sessions of every project are then refused
//! (`semantics_tainted`) until `proof project flight repin-semantics`
//! rebuilds clean and re-pins.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const PIN_SCHEMA: &str = "aethyme.proof-semantics-pin/v1";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SemanticsPin {
    pub schema: String,
    /// Git tree hash of the semantics directory; `None` when it is no repository.
    pub revision: Option<String>,
    /// Contents of its `lean-toolchain`.
    pub toolchain: Option<String>,
    pub digest: String,
    pub pinned_at: String,
    /// Why flight sessions are blocked; `None` when they are not.
    pub tainted: Option<String>,
}

/// What is on disk. An unreadable pin file is `Corrupt`, never "no pin": a
/// pin that cannot be read fails closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinState {
    Missing,
    Corrupt(String),
    Valid(SemanticsPin),
}

fn path(main_root: &Path) -> PathBuf {
    main_root
        .join(super::project_dir::PROJECTS_DIR)
        .join("flight/semantics.pin.json")
}

pub fn load(main_root: &Path) -> PinState {
    match std::fs::read(path(main_root)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => PinState::Missing,
        Err(error) => PinState::Corrupt(format!("the semantics pin cannot be read: {error}")),
        Ok(bytes) => match serde_json::from_slice::<SemanticsPin>(&bytes) {
            Ok(pin) if pin.schema == PIN_SCHEMA => PinState::Valid(pin),
            Ok(_) => PinState::Corrupt("the semantics pin has an unknown schema".into()),
            Err(error) => PinState::Corrupt(format!("the semantics pin is unreadable: {error}")),
        },
    }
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
    let mut pin = match load(main_root) {
        PinState::Valid(pin) => pin,
        _ => SemanticsPin::default(),
    };
    pin.schema = PIN_SCHEMA.into();
    pin.tainted = Some(reason.into());
    save(main_root, &pin)
}
