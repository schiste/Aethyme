//! The four-variant visibility taxonomy.

use serde::{Deserialize, Serialize};

/// Symbol visibility, in the canonical four-variant taxonomy.
///
/// Languages with finer-grained visibility map to the closest variant:
/// - Rust `pub(crate)` → `Module`
/// - C# / Java `internal` / package-private → `Module`
/// - Python's `_underscore` convention → `Private` (when respected)
/// - TS access modifiers map 1:1 (public/private/protected)
///
/// Languages without an explicit visibility (e.g., Go's
/// capitalization convention) carry the resolved visibility in this
/// field (uppercased identifier → Public, lowercased → Module).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// Accessible everywhere.
    Public,
    /// Accessible only within the defining type / function.
    Private,
    /// Accessible within the defining type and its subtypes.
    Protected,
    /// Accessible only within the defining module / package / crate.
    Module,
}

impl Visibility {
    pub const fn name(self) -> &'static str {
        match self {
            Visibility::Public => "public",
            Visibility::Private => "private",
            Visibility::Protected => "protected",
            Visibility::Module => "module",
        }
    }

    pub fn from_name(name: &str) -> Result<Visibility, UnknownVisibility> {
        Ok(match name {
            "public" => Visibility::Public,
            "private" => Visibility::Private,
            "protected" => Visibility::Protected,
            "module" => Visibility::Module,
            _ => return Err(UnknownVisibility { given: name.into() }),
        })
    }
}

/// Every [`Visibility`] in declaration order.
pub const ALL_VISIBILITIES: &[Visibility] = &[
    Visibility::Public,
    Visibility::Private,
    Visibility::Protected,
    Visibility::Module,
];

/// Returned by [`Visibility::from_name`] when the given string does
/// not match any known visibility.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnknownVisibility {
    given: Box<str>,
}

impl UnknownVisibility {
    pub fn given(&self) -> &str {
        &self.given
    }
}

impl std::fmt::Display for UnknownVisibility {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown visibility: {:?}", self.given)
    }
}

impl std::error::Error for UnknownVisibility {}
