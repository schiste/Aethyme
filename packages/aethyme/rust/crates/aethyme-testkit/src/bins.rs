//! Build-if-missing resolution of the product binaries.
//!
//! Successor to `tests/support/engine_binary.py` and the binary half of
//! `tests/support/cli_invoke.py`.
//!
//! Two deliberate carry-overs from the retired Python harness:
//!
//! * **No environment-dependent skips.** A build failure is an
//!   `AssertionError`, never a skip. Environment-dependent skips are a
//!   known gate blind spot (python-retirement-plan.md, cross-phase
//!   risks): a suite that quietly skips its subject looks identical to a
//!   suite that passes.
//! * **`CARGO_TARGET_DIR` is honoured**, because the broker gates share
//!   one target dir across merge-simulation worktrees.
//!
//! One deliberate divergence: instead of "use whatever binary exists,
//! newest mtime wins", every resolution runs `cargo build` first. The
//! Python harness could not afford that (it paid a cargo invocation per
//! pytest session and hand-rolled a staleness check over `rglob("*.rs")`
//! to avoid it); a Rust test binary is already running inside a cargo
//! build graph, so an up-to-date `cargo build --bin` is nearly free and
//! removes the staleness question entirely. It also removes the
//! CPython `rglob`-ordering landmine the old staleness scan carried.

use std::path::PathBuf;

mod resolve;

pub use resolve::{cargo_bin, target_dir};

/// Opt-in: use the binaries a previous `cargo build --bins` produced instead
/// of building them here. CI sets it in the steps that follow its explicit
/// build of the same tree, because nextest runs each test in its own process:
/// the per-process cache below then saves nothing, and roughly a thousand
/// `cargo build` calls queued on cargo's build lock for minutes each. A missing
/// binary panics instead of falling back to a build, so a misconfigured job
/// fails loudly rather than slowly.
const PREBUILT_BINS_ENV: &str = "AETHYME_TESTKIT_PREBUILT_BINS";

/// The `aethyme` router binary — the single entry point every
/// implementation-blind CLI suite drives.
pub fn aethyme_bin() -> PathBuf {
    cargo_bin("aethyme")
}

/// The engine daemon/CLI sibling (`aethyme-engine-cli`).
pub fn engine_bin() -> PathBuf {
    cargo_bin("aethyme-engine-cli")
}

/// The fragment writer (`aethyme-graph-index`).
pub fn graph_index_bin() -> PathBuf {
    cargo_bin("aethyme-graph-index")
}
