//! Change-based profile inference (#1216).
//!
//! `[[rules]]` map changed paths to a minimum profile. The session's diff
//! against its base fires rules; the inferred minimum is the highest-ranked
//! profile any fired rule names, or `default_profile` when none fires. A
//! path matching a rule's `exclude` never fires that rule (#1290).
//!
//! Inference is **raise-only**: `env up` refuses a profile ranked below the
//! minimum and lists the rules and paths that fired. A higher profile is
//! allowed with a recorded reason. A wrong rule is fixed by editing
//! `environments.toml`, which is policy-classified and so reviewed; there is
//! deliberately no flag to go lower, because it would be the first thing an
//! agent reached for.
//!
//! Globs use `globset` with `literal_separator`, like gate triggers: `*`
//! stays within one path segment and `**` crosses directories, so
//! `src/**/*.rs` matches `src/a/b.rs`.

use serde::Serialize;
use std::collections::BTreeMap;

mod changes;
mod diff_base;
mod inference;
mod rules;

use changes::{git, name_status_paths};
pub use diff_base::{changed_paths, diff_base};
pub use inference::{below_minimum, infer, infer_range};
pub use rules::{enabled_components, profile_rank};
use rules::{rank_of, rule_set};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FiredRule {
    pub rule: String,
    pub min_profile: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Inference {
    /// The minimum profile for these paths.
    pub minimum: String,
    pub rank: u32,
    pub fired: Vec<FiredRule>,
    /// Changed paths no rule matched.
    pub unmatched: Vec<String>,
    pub changed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RangeReport {
    pub commits: usize,
    /// Commits per inferred minimum profile.
    pub profiles: BTreeMap<String, usize>,
    /// The rule that fired most often, per profile.
    pub top_rule: BTreeMap<String, String>,
}

/// A session's live environment ranked below the profile its changes now
/// require (#1273), for `broker status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BelowMinimum {
    pub session_id: i64,
    pub env_id: String,
    pub profile: String,
    pub minimum: String,
    /// `rule -> min_profile (paths)` for each rule that fired.
    pub rules: Vec<String>,
}
