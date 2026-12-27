//! Parsing the setting from configuration text.

use super::*;

pub(crate) fn setting_from_text(text: Option<&str>) -> Setting {
    let Some(text) = text else {
        return Setting::Off;
    };
    let value = match text.parse::<toml::Value>() {
        Ok(value) => value,
        // An unreadable file stays the legacy behaviour, unless it visibly
        // opted in: a broken opt-in must not silently turn capture off.
        Err(error) if mentions_collaboration(text) => {
            return Setting::Unsupported {
                code: "config_unreadable",
                detail: format!(
                    ".aethyme/config.toml mentions [collaboration] but is not valid TOML \
                     ({}), so the capture policy cannot be read",
                    error.message()
                ),
            };
        }
        Err(_) => return Setting::Off,
    };
    let table = match value.get("collaboration") {
        None => return Setting::Off,
        Some(toml::Value::Table(table)) => table,
        Some(other) => {
            return Setting::Unsupported {
                code: "unsupported_policy",
                detail: format!(
                    "collaboration is a {}, not a [collaboration] table",
                    other.type_str()
                ),
            };
        }
    };
    let policy = match table.get("capture") {
        None => return Setting::Off,
        Some(toml::Value::String(value)) => match value.as_str() {
            "off" => return Setting::Off,
            "advisory" => CapturePolicy::Advisory,
            "required" => CapturePolicy::Required,
            other => {
                return Setting::Unsupported {
                    code: "unsupported_policy",
                    detail: format!(
                        "[collaboration] capture = {other:?} is not a policy this binary \
                         implements, so it is treated as required and not satisfied"
                    ),
                };
            }
        },
        Some(other) => {
            return Setting::Unsupported {
                code: "unsupported_policy",
                detail: format!(
                    "[collaboration] capture = {other} is not a policy this binary implements, \
                     so it is treated as required and not satisfied"
                ),
            };
        }
    };
    // A key this binary does not implement may change what the policy means
    // (§6.7). Under required capture it is refused rather than half-applied,
    // because required gates the submit. Under advisory it is ignored and
    // reported: a typo, or a key a newer binary added, never stops a submit
    // advisory capture cannot block anyway. A repository that has not
    // enabled capture is unaffected.
    let mut unknown: Vec<&str> = table
        .keys()
        .map(String::as_str)
        .filter(|key| !KNOWN_SETTINGS.contains(key))
        .collect();
    unknown.sort_unstable();
    if !unknown.is_empty() && policy == CapturePolicy::Required {
        return Setting::Unsupported {
            code: "unknown_setting",
            detail: format!(
                "[collaboration] has {} this binary does not implement ({}); only {} are \
                 understood, so the policy is treated as required and not satisfied",
                if unknown.len() == 1 {
                    "a setting"
                } else {
                    "settings"
                },
                unknown.join(", "),
                KNOWN_SETTINGS.join(" and ")
            ),
        };
    }
    let project = match table.get("project") {
        Some(toml::Value::String(key)) => ProjectKey::parse(key).map_err(|error| error.to_string()),
        Some(other) => Err(format!("project must be a string, not {other}")),
        None => Err("no project is configured".into()),
    };
    Setting::On {
        policy,
        project,
        ignored: unknown.into_iter().map(str::to_string).collect(),
    }
}
