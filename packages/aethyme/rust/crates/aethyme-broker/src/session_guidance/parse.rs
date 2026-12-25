//! Parsing the working agreement.

use super::*;

/// Resolve the agreement from configuration text. `None` text means there
/// is no `.aethyme/config.toml`.
pub fn from_config_text(text: Option<&str>, push_enabled: bool) -> SessionGuidance {
    let authorizations = StandingAuthorizations::from_config_text(text);
    let default = |warning: Option<String>| SessionGuidance {
        lines: default_guidance(push_enabled),
        source: GuidanceSource::Default,
        warning,
        authorizations,
    };
    let Some(text) = text else {
        return default(None);
    };
    let value = match text.parse::<toml::Value>() {
        Ok(value) => value,
        // An unreadable file is reported by the commands that own the
        // sections it breaks; the agreement just uses its default.
        Err(_) => return default(None),
    };
    let Some(guidance) = value
        .get("session")
        .and_then(|section| section.get("guidance"))
    else {
        return default(None);
    };
    match validate(guidance) {
        Ok(lines) if lines.is_empty() => SessionGuidance {
            lines,
            source: GuidanceSource::Disabled,
            warning: None,
            authorizations,
        },
        Ok(lines) => SessionGuidance {
            lines,
            source: GuidanceSource::Repository,
            warning: None,
            authorizations,
        },
        Err(reason) => default(Some(format!(
            "[session] guidance ignored ({reason}); showing the default working agreement"
        ))),
    }
}

fn validate(guidance: &toml::Value) -> Result<Vec<String>, String> {
    let Some(entries) = guidance.as_array() else {
        return Err("it must be a list of strings".into());
    };
    if entries.len() > MAX_GUIDANCE_LINES {
        return Err(format!(
            "{} entries; at most {MAX_GUIDANCE_LINES} are allowed",
            entries.len()
        ));
    }
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let line = entry
                .as_str()
                .ok_or_else(|| format!("entry {} is not a string", index + 1))?
                .trim();
            if line.is_empty() {
                return Err(format!("entry {} is empty", index + 1));
            }
            if line.contains(['\n', '\r']) {
                return Err(format!("entry {} spans several lines", index + 1));
            }
            let chars = line.chars().count();
            if chars > MAX_GUIDANCE_LINE_CHARS {
                return Err(format!(
                    "entry {} is {chars} characters; at most {MAX_GUIDANCE_LINE_CHARS} are allowed",
                    index + 1
                ));
            }
            Ok(line.to_owned())
        })
        .collect()
}
