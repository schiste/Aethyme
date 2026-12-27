use super::*;

/// The package name of a launcher argument or a `match_packages` element,
/// without its version; `None` when it is not a registry package name.
pub fn package_name(word: &str) -> Option<String> {
    parse_spec(word).map(|spec| spec.name)
}

/// The version a package spec asks for (`latest` included).
pub fn package_version(word: &str) -> Option<String> {
    parse_spec(word).and_then(|spec| spec.version)
}

pub(super) fn valid_executable(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'))
}
