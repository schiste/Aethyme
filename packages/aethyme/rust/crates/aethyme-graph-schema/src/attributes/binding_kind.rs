//! [`BindingKind`] and its canonical names.

use serde::{Deserialize, Serialize};

/// For cross-language edges, the convention used to bridge the
/// language boundary.
///
/// Most cross-language calls go through one of four well-known
/// bindings; the fifth variant `Unknown` covers anything we can't
/// classify. Edge attributes on `Calls`/`Imports`/`Uses` use this
/// when `language_boundary: true`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BindingKind {
    /// Python ↔ Rust via PyO3.
    Pyo3,
    /// Node.js ↔ Rust via napi-rs / N-API.
    Napi,
    /// JavaScript ↔ Rust via wasm-bindgen.
    WasmBindgen,
    /// C-style FFI (extern "C" boundaries, dlopen, etc.).
    Ffi,
    /// A cross-language binding we couldn't classify.
    Unknown,
}

impl BindingKind {
    pub const fn name(self) -> &'static str {
        match self {
            BindingKind::Pyo3 => "pyo3",
            BindingKind::Napi => "napi",
            BindingKind::WasmBindgen => "wasm_bindgen",
            BindingKind::Ffi => "ffi",
            BindingKind::Unknown => "unknown",
        }
    }

    pub fn from_name(name: &str) -> Result<BindingKind, UnknownBindingKind> {
        Ok(match name {
            "pyo3" => BindingKind::Pyo3,
            "napi" => BindingKind::Napi,
            "wasm_bindgen" => BindingKind::WasmBindgen,
            "ffi" => BindingKind::Ffi,
            "unknown" => BindingKind::Unknown,
            _ => return Err(UnknownBindingKind { given: name.into() }),
        })
    }
}

/// Every [`BindingKind`] in declaration order.
pub const ALL_BINDING_KINDS: &[BindingKind] = &[
    BindingKind::Pyo3,
    BindingKind::Napi,
    BindingKind::WasmBindgen,
    BindingKind::Ffi,
    BindingKind::Unknown,
];

/// Returned by [`BindingKind::from_name`] when the given string does
/// not match any known binding kind.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnknownBindingKind {
    given: Box<str>,
}

impl UnknownBindingKind {
    pub fn given(&self) -> &str {
        &self.given
    }
}

impl std::fmt::Display for UnknownBindingKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown binding kind: {:?}", self.given)
    }
}

impl std::error::Error for UnknownBindingKind {}
