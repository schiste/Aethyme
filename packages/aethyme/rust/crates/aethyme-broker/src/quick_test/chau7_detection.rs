//! Detecting a Chau7 terminal from environment marker names.

use super::Chau7Probe;

pub fn detect_chau7_environment() -> Chau7Probe {
    let pairs: Vec<(String, String)> = std::env::vars().collect();
    detect_chau7_from_pairs(
        pairs
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    )
}

pub(super) fn detect_chau7_from_pairs<'a>(
    pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Chau7Probe {
    let mut markers = Vec::new();
    for (key, value) in pairs {
        let detected = key.starts_with("CHAU7_")
            || (key == "TERM_PROGRAM" && value == "Chau7")
            || (key == "__CFBundleIdentifier" && value.contains("chau7"))
            || (key == "ANTHROPIC_EXTRA_HEADERS" && value.contains("X-Chau7-"));
        if detected && !markers.iter().any(|seen| seen == key) {
            markers.push(key.to_string());
        }
    }
    Chau7Probe {
        detected: !markers.is_empty(),
        markers,
    }
}
