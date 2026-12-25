//! Compare-and-set of one store meta value.

use super::*;

/// Why a compare-and-set update of a meta value failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) enum MetaUpdateFailure {
    /// Every try lost to another writer.
    CasExhausted(String),
    /// The store (or serialisation) refused.
    Store(String),
}

impl MetaUpdateFailure {
    /// The counter-safe cause name.
    pub(in super::super) fn cause(&self) -> &'static str {
        match self {
            Self::CasExhausted(_) => "cas_exhausted",
            Self::Store(_) => "store_error",
        }
    }
}

impl std::fmt::Display for MetaUpdateFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CasExhausted(message) | Self::Store(message) => formatter.write_str(message),
        }
    }
}

/// Change the JSON value at `key` atomically: read, change, then
/// compare-and-set, retried when another writer got in between.
pub(super) fn update_store_meta_json<T>(
    store: &crate::BrokerStore,
    key: &str,
    change: impl FnMut(&mut T),
) -> Result<(), String>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Default,
{
    update_store_meta_json_classified(store, key, change).map_err(|error| error.to_string())
}

/// [`update_store_meta_json`], keeping why it failed.
pub(super) fn update_store_meta_json_classified<T>(
    store: &crate::BrokerStore,
    key: &str,
    mut change: impl FnMut(&mut T),
) -> Result<(), MetaUpdateFailure>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Default,
{
    let store_error = |error: &dyn std::fmt::Display| MetaUpdateFailure::Store(error.to_string());
    for _ in 0..32 {
        let current = store.meta_get(key).map_err(|error| store_error(&error))?;
        let mut value = current
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default();
        change(&mut value);
        let next = serde_json::to_string(&value).map_err(|error| store_error(&error))?;
        if store
            .meta_compare_and_set(key, current.as_deref(), &next)
            .map_err(|error| store_error(&error))?
        {
            return Ok(());
        }
    }
    Err(MetaUpdateFailure::CasExhausted(format!(
        "{key} kept changing under concurrent writers"
    )))
}
