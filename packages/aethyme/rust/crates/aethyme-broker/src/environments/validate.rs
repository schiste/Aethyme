//! Static validation of an environments file (#1209). Spawns nothing and
//! opens no host state: the host settings it needs are passed in.
//!
//! Every problem is collected rather than stopping at the first, and every
//! diagnostic names where it is (file, profile, component, field) and how to
//! fix it, because the reader is usually an agent that will act on exactly
//! what the message says.

use serde::Serialize;

mod budget_outcomes;
mod collector;
mod component;
mod file;
mod health;
mod names;
mod paths;
mod pools;
mod prebuild;
mod profile;
mod repository_settings;

use budget_outcomes::validate_budget_outcomes;
use component::validate_component;
pub use file::validate;
use health::validate_health;
use names::valid_env_name;
pub use names::{effective_rank, env_suffix, valid_name};
use paths::validate_paths;
pub use paths::{declared_engine, find_cycle};
pub use pools::{pool_limit, profile_pool};
use pools::{valid_route_domain, validate_pools};
use prebuild::validate_prebuild;
use profile::validate_profile;
use repository_settings::{validate_budgets, validate_keep_awake};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    /// Stable machine code, e.g. `depends_on_cycle`.
    pub code: &'static str,
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub message: String,
    pub fix: String,
}

struct Collector<'a> {
    file: &'a str,
    out: Vec<Diagnostic>,
}
