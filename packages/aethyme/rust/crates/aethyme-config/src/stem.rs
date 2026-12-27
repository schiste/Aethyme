//! Which stems are safe to turn into file names.

use super::*;

pub(super) fn validate_stem(stem: &str) -> Result<(), ConfigSourceError> {
    let path = Path::new(stem);
    let mut components = path.components();
    let one_normal_component = matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none();
    let portable_component = !stem.is_empty()
        && stem != "."
        && stem != ".."
        && !stem.ends_with([' ', '.'])
        && !is_reserved_windows_device_name(stem)
        && !stem.chars().any(|ch| {
            ch.is_control() || matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        });
    if one_normal_component && portable_component {
        return Ok(());
    }
    Err(ConfigSourceError::Invalid {
        path: Path::new(CONFIG_DIR).join("<invalid-stem>"),
        location: None,
        key_path: None,
        code: "config_invalid_stem",
        message: format!("configuration stem {stem:?} must be a safe single path component"),
    })
}

fn is_reserved_windows_device_name(stem: &str) -> bool {
    let basename = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    matches!(
        basename.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        basename.strip_prefix(*prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}
