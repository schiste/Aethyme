//! Reading numeric option values.

use super::*;

impl FlagSpec {
    pub const fn flag(name: &'static str) -> Self {
        Self {
            name,
            arity: Arity::Flag,
        }
    }

    pub const fn value(name: &'static str) -> Self {
        Self {
            name,
            arity: Arity::Value,
        }
    }
}

pub(super) fn unknown_flag_error(command: &str, name: &str, specs: &[FlagSpec]) -> String {
    let mut accepted: Vec<&str> = specs.iter().map(|spec| spec.name).collect();
    accepted.sort_unstable();
    accepted.dedup();
    format!(
        "usage: {command}: unknown flag {name}\naccepted flags: {}",
        accepted.join(", ")
    )
}

/// The two JSON spellings, as specs. Pass to [`parse`] on every command
/// that emits JSON.
pub fn json_specs() -> [FlagSpec; 2] {
    [FlagSpec::flag("--json"), FlagSpec::flag("--json-output")]
}
