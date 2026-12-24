//! The paths an exchange may cover.

use super::*;

pub(super) fn paths(values: &[String]) -> Result<(), ExchangeError> {
    if values.is_empty() || values.len() > 64 {
        return Err(invalid("scope paths"));
    }
    let mut unique = BTreeSet::new();
    for v in values {
        if v.len() > 1024
            || v.chars().any(char::is_control)
            || v.contains('\\')
            || v.split('/').any(|p| p.is_empty() || p == "." || p == "..")
            || !unique.insert(v)
        {
            return Err(invalid("scope path"));
        }
    }
    Ok(())
}

pub(super) fn revision_paths(values: &[String]) -> Result<(), ExchangeError> {
    if values.len() > 64 {
        return Err(invalid("scope paths"));
    }
    if !values.is_empty() {
        paths(values)?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "paths",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Scope {
    Project,
    Paths(Vec<String>),
}

impl Scope {
    pub fn validate(&self) -> Result<(), ExchangeError> {
        match self {
            Self::Project => Ok(()),
            Self::Paths(p) => paths(p),
        }
    }
}
