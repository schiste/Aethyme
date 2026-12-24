//! The file names and relative paths of a stem.

use super::*;

/// The candidate file names for a stem: `<stem>.toml`, `<stem>.yaml`,
/// `<stem>.yml`.
#[must_use]
pub fn candidate_file_names(stem: &str) -> [String; 3] {
    CONFIG_EXTENSIONS.map(|extension| format!("{stem}.{extension}"))
}

/// The candidate repository-relative paths for a stem under [`CONFIG_DIR`],
/// for example `.aethyme/gates.toml`, `.aethyme/gates.yaml`,
/// `.aethyme/gates.yml`.
#[must_use]
pub fn candidate_relpaths(stem: &str) -> [String; 3] {
    CONFIG_EXTENSIONS.map(|extension| format!("{CONFIG_DIR}/{stem}.{extension}"))
}

/// The repository-relative path a stem is written to in `format`.
#[must_use]
pub fn relpath_for(stem: &str, format: ConfigFormat) -> String {
    format!("{CONFIG_DIR}/{stem}.{}", format.extension())
}

/// When `relpath` is one of a stem's configuration twins
/// (`.aethyme/<stem>.{toml,yaml,yml}`), the stem it configures.
#[must_use]
pub fn config_stem_of(relpath: &str) -> Option<&'static str> {
    let file = relpath.strip_prefix(CONFIG_DIR)?.strip_prefix('/')?;
    let (stem, extension) = file.rsplit_once('.')?;
    ConfigFormat::from_extension(extension)?;
    CONFIG_STEMS
        .iter()
        .copied()
        .find(|candidate| *candidate == stem)
}
