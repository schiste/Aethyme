//! E1's original composition fixtures FX01–FX07 and their behavior oracle.
//!
//! First added as a provisional stand-in so that L4 (#663–#665) could be
//! built before E1 (#650) ran, these inputs were then adopted unchanged as
//! E1's original frozen inputs. They are hashed in
//! `fixtures/composition-e1/frozen-input-inventory.json`, and the Q1 record is
//! `evidence/q1-composition-profile.json`. The "provisional" label is
//! superseded. The directory and `INPUTS_SCHEMA` keep their original names,
//! because renaming either would change frozen paths or digests. See
//! `packages/aethyme/docs/architecture/local-v3-e1-profile.md` and
//! `packages/aethyme/docs/architecture/local-v3-l4-provisional-fixtures.md`.
//!
//! The data is split in two:
//!
//! * `fixtures/composition-provisional/inputs/{cases,held-out}/<case>/`:
//!   what a composer may know. Neutral tree ids (`t0`…), contribution ids
//!   (`c1`…) and scenario ids (`s1`…), whole `trees/` and `contributions/`,
//!   and `inputs.json`.
//! * `expectations/` and `oracle-selftest/`: the answer key, read only by
//!   [`judge`] and [`judge_scenario`] inside this module.
//!
//! **The composer-facing API is everything public here.** A composer test
//! loads a [`CaseInput`], calls [`CaseInput::materialize`] for one scenario,
//! composes from the Git repository and the scenario's [`ScenarioInput`],
//! and hands the result to [`judge_scenario`]. Nothing public exposes a
//! required outcome, a behavior, a measured column or a fixture path. The
//! oracle shares no code with any composer, and a conflict-free merge is
//! never evidence of success: only the behaviors and preservation checks
//! are.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

mod dirs;
mod files;
mod git;
mod html;
mod load;
mod lookup;
mod materialize;
mod oracle;
#[cfg(test)]
mod tests;
mod validate;

pub use files::tree_files;
pub use oracle::{Observed, Outcome, Verdict, judge, judge_scenario};

const INPUTS_SCHEMA: &str = "aethyme.composition-inputs/provisional-v0";

fn fixtures_root() -> PathBuf {
    crate::rust_workspace_root().join("crates/aethyme-testkit/fixtures/composition-provisional")
}

/// FX01–FX07, in case order.
pub fn cases() -> Vec<CaseInput> {
    load_kind("cases")
}

/// Held-out variants. Run them only to report how a frozen composer
/// generalizes; never use them to tune one.
pub fn held_out_cases() -> Vec<CaseInput> {
    load_kind("held-out")
}

fn load_kind(kind: &str) -> Vec<CaseInput> {
    let dir = fixtures_root().join("inputs").join(kind);
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|error| panic!("read {}: {error}", dir.display()))
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.join("inputs.json").is_file())
        .collect();
    dirs.sort();
    dirs.iter().map(|dir| CaseInput::load(dir, kind)).collect()
}

/// One case, as a composer may see it.
#[derive(Debug, Clone)]
pub struct CaseInput {
    /// `FX01`…`FX07`, or `HX..` for a held-out variant.
    pub case: String,
    pub contributions: Vec<ContributionInput>,
    pub scenarios: Vec<ScenarioInput>,
    trees: BTreeMap<String, TreeSpec>,
    dir: PathBuf,
    kind: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct TreeSpec {
    /// Part of accepted history. False for an intermediate integration no
    /// record explains.
    accepted: bool,
    #[serde(default)]
    parent: Option<String>,
}

/// A contribution's metadata. Its source is in the materialized repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContributionInput {
    pub id: String,
    pub base: BaseRef,
    /// Exact prerequisite contributions (a pin on that revision).
    pub requires: Vec<String>,
    /// Contributions that are accepted together or not at all.
    pub atomic_group: Option<String>,
    /// Another revision of the same change: it fills the same place in its
    /// atomic group, and selecting both revisions competes.
    pub revision_of: Option<String>,
    pub synthesized: bool,
    pub derived_from: Vec<String>,
}

/// Where a contribution's base comes from. Tree names are neutral ids;
/// only [`Materialized`] says which commits are accepted history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaseRef {
    Tree(String),
    Contribution(String),
}

/// Everything a composer may see about a scenario.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioInput {
    pub id: String,
    /// The accepted tree the candidate starts from.
    pub baseline: String,
    pub request: Request,
    /// Application orders to run, each at least twice (see
    /// [`judge_scenario`]). Every order of a `commutative` scenario must
    /// give the same outcome and a byte-identical tree. Empty for a
    /// subtraction, which the composer orders itself.
    pub orders: Vec<Vec<String>>,
    pub commutative: bool,
    /// Contributions whose original source is not retained:
    /// [`CaseInput::materialize`] leaves them out.
    #[serde(default)]
    pub unretained: Vec<String>,
}

/// Either `compose` (optionally with repeated `deliveries`) or `subtract`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Compose these contributions, each delivered once…
    #[serde(default)]
    pub compose: Vec<String>,
    /// …unless `deliveries` lists the delivery sequence, repeats included.
    #[serde(default)]
    pub deliveries: Vec<String>,
    #[serde(default)]
    pub subtract: Option<Subtract>,
}

/// Remove `remove` from the synthesized contribution `from`, keeping `keep`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subtract {
    pub from: String,
    pub remove: Vec<String>,
    pub keep: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawInputs {
    schema: String,
    case: String,
    trees: BTreeMap<String, TreeSpec>,
    contributions: Vec<RawContribution>,
    scenarios: Vec<ScenarioInput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawContribution {
    id: String,
    base: String,
    #[serde(default)]
    requires: Vec<String>,
    #[serde(default)]
    atomic_group: Option<String>,
    #[serde(default)]
    revision_of: Option<String>,
    #[serde(default)]
    synthesized: bool,
    #[serde(default)]
    derived_from: Vec<String>,
}

/// One scenario's case written into a fresh Git repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Materialized {
    pub repo: PathBuf,
    /// The scenario's baseline commit.
    pub baseline: String,
    /// Accepted history: the baseline and its accepted ancestors, newest
    /// first. A contribution whose base is neither one of these nor the
    /// result of a retained contribution has an unknown base.
    pub accepted: Vec<String>,
    /// Retained contribution id → its exact base and result commits.
    pub contributions: BTreeMap<String, ContributionCommits>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContributionCommits {
    pub base: String,
    pub result: String,
}

struct Writer<'a> {
    case: &'a CaseInput,
    repo: &'a Path,
    trees: BTreeMap<String, String>,
    contributions: BTreeMap<String, ContributionCommits>,
}
