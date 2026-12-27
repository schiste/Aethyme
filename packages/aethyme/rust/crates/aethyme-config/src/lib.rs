//! One loader for the human-authored `.aethyme` configuration files (#1223).
//!
//! The shared loader can resolve a human-authored configuration file for a
//! stem under .aethyme as TOML, YAML or YML. Individual workflows may
//! intentionally accept a narrower format; the environment-profile CLI
//! currently remains TOML-only. Exactly one twin may exist: two present is an
//! error naming both, because a stale twin silently shadowing the real policy
//! is exactly the confusion the broker exists to prevent.
//!
//! The strict YAML subset:
//!
//! - YAML 1.2 core schema: `on`, `yes` and `no` are strings, `010` is decimal;
//! - duplicate keys are an error;
//! - `null` (`~`, `null`, an empty value) is an error: TOML has no null, an
//!   omitted key means "unset";
//! - tags (`!foo`, `!!str`) and merge keys (`<<`) are refused;
//! - anchors and aliases are allowed, under an expansion cap;
//! - keys must be strings;
//! - integers outside `i64` are refused, the same range as TOML;
//! - only one document: multi-document streams are refused.

pub use locate::Location;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

mod config_text;
mod deserialize;
mod document;
mod error;
mod format;
mod key_path;
mod load;
mod load_with;
mod locate;
mod names;
mod normalize;
mod parse;
mod presence;
mod resolve;
mod spans;
mod stem;
mod yaml;

pub use key_path::{join_index_path, join_key_path};
pub use load::{load_config, read_config_text, read_config_toml};
pub use load_with::{load_config_with, read_config_text_with, try_read_config_text_with};
pub use names::{candidate_file_names, candidate_relpaths, config_stem_of, relpath_for};
pub use normalize::normalized_bytes;
pub use parse::{parse_config_text, parse_config_text_at};
pub use presence::{
    config_exists, is_config_twin, present_config_paths, present_config_paths_checked,
};
pub use resolve::{config_path_or_default, resolve_config_path};
use stem::validate_stem;

/// Directory, relative to a checkout root, holding the configuration files.
pub const CONFIG_DIR: &str = ".aethyme";

/// The human-authored configuration stems this loader serves. Generated JSON
/// (`.aethyme/generated/*.json`, `.aethyme/overrides/*.json`) is out of scope.
pub const CONFIG_STEMS: &[&str] = &["config", "gates", "prepare", "broker", "environments"];

/// Accepted file extensions, in the order candidates are reported.
pub const CONFIG_EXTENSIONS: [&str; 3] = ["toml", "yaml", "yml"];

/// Cap on how many times one YAML anchor may be expanded. Profiles that share
/// fragments stay far below it; an alias bomb trips it in milliseconds.
pub const YAML_ALIAS_EXPANSION_CAP: usize = 256;

/// Cap on the total number of YAML nodes after alias expansion.
pub const YAML_NODE_CAP: usize = 100_000;

/// The source format of a configuration file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConfigFormat {
    Toml,
    Yaml,
}

impl fmt::Display for ConfigFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Raw configuration text with its resolved path and format, before parsing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigText {
    pub path: PathBuf,
    pub format: ConfigFormat,
    pub text: String,
}

/// Key path to source location. Paths use dotted keys with `[i]` for array
/// items, for example `review.rules[0].name`; keys that are not bare TOML
/// keys are double-quoted, as TOML prints them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigSpans {
    locations: BTreeMap<String, Location>,
}

/// A parsed configuration file in either format.
#[derive(Clone, Debug, PartialEq)]
pub struct ConfigDocument {
    pub format: ConfigFormat,
    pub path: PathBuf,
    /// The configuration as the value model every subsystem consumes.
    pub value: toml::Value,
    pub spans: ConfigSpans,
}

/// Why a configuration file could not be resolved, read or parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigSourceError {
    /// More than one twin of a stem exists.
    Ambiguous { stem: String, paths: Vec<PathBuf> },
    /// The candidate could not be inspected or read.
    Read { path: PathBuf, message: String },
    /// The file is not valid configuration.
    Invalid {
        path: PathBuf,
        location: Option<Location>,
        key_path: Option<String>,
        /// Stable machine code, for example `yaml_null` or `yaml_duplicate_key`.
        code: &'static str,
        message: String,
    },
}

#[cfg(test)]
mod tests;
