//! Which files must not be shown.

use super::*;

/// The paths named by a `diff --git a/x b/x` line, which end in the new name.
pub(super) fn secret_path_in_header(header: &str) -> bool {
    let names = header.trim_start_matches("diff --git ");
    names
        .rsplit_once(" b/")
        .or_else(|| names.rsplit_once(" \"b/"))
        .is_some_and(|(old, new)| {
            is_secret_path(new.trim_end_matches('"')) || is_secret_path(old.trim_matches('"'))
        })
}

/// Files whose whole purpose is holding credentials. Examples of them are not.
pub(crate) fn is_secret_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    if name.ends_with(".example")
        || name.ends_with(".sample")
        || name.ends_with(".template")
        || name.ends_with(".dist")
        || name.ends_with(".pub")
    {
        return false;
    }
    name == ".env"
        || name.starts_with(".env.")
        || [".pem", ".key", ".p12", ".pfx", ".jks", ".keystore"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
        || ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        || matches!(
            name.as_str(),
            ".npmrc" | ".pypirc" | ".netrc" | ".pgpass" | ".git-credentials" | "credentials"
        )
        || ["credentials", "secrets"].iter().any(|stem| {
            [".json", ".yml", ".yaml", ".toml", ".env"]
                .iter()
                .any(|suffix| name == format!("{stem}{suffix}"))
        })
}
