//! Typed reads with located errors.

use super::*;

impl ConfigDocument {
    /// Deserialize the whole document into `T`. A type error names its key
    /// path and that path's `file:line:col`, in either format.
    pub fn deserialize<T: serde::de::DeserializeOwned>(&self) -> Result<T, ConfigSourceError> {
        self.deserialize_value(&self.value, "")
    }

    /// Deserialize the value at `key_path` (one top-level key, or a dotted
    /// path) into `T`; `Ok(None)` when absent.
    pub fn deserialize_at<T: serde::de::DeserializeOwned>(
        &self,
        key_path: &[&str],
    ) -> Result<Option<T>, ConfigSourceError> {
        let mut value = &self.value;
        let mut display = String::new();
        for key in key_path {
            match value.get(key) {
                Some(next) => value = next,
                None => return Ok(None),
            }
            display = join_key_path(&display, key);
        }
        self.deserialize_value(value, &display).map(Some)
    }

    fn deserialize_value<T: serde::de::DeserializeOwned>(
        &self,
        value: &toml::Value,
        prefix: &str,
    ) -> Result<T, ConfigSourceError> {
        value.clone().try_into::<T>().map_err(|error| {
            let rendered = error.to_string();
            let (message, key) = match rendered.split_once("\nin `") {
                Some((message, rest)) => (
                    message.trim().to_string(),
                    rest.trim_end().trim_end_matches('`').to_string(),
                ),
                None => (rendered.trim().to_string(), String::new()),
            };
            let key = match (prefix.is_empty(), key.is_empty()) {
                (true, _) => key,
                (false, true) => prefix.to_string(),
                (false, false) => format!("{prefix}.{key}"),
            };
            let mut error = self.error_at(&key, message);
            if let ConfigSourceError::Invalid { code, .. } = &mut error {
                *code = "config_type";
            }
            error
        })
    }
}
