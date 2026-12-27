//! Which toolchain versions are still needed.

use super::*;

/// The exact version a toolchain directory holds, if it is one: `1.92.0` of
/// `1.92.0-<host>`, `nightly-2026-01-31` of `nightly-2026-01-31-<host>`, or a
/// Node image's whole name. Channel toolchains follow their channel and stay.
fn exact_version(rule: RuleId, name: &str) -> Option<String> {
    let exact = |version: &&str| {
        version.split('.').count() == 3
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    };
    if rule == RuleId::NodeImage {
        return Some(name).filter(exact).map(str::to_string);
    }
    match name.strip_prefix("nightly-") {
        Some(dated) => dated
            .get(..10)
            .filter(|date| date.bytes().filter(u8::is_ascii_digit).count() == 8)
            .map(|date| format!("nightly-{date}")),
        None => name
            .split_once('-')
            .map(|(version, _)| version)
            .filter(exact)
            .map(str::to_string),
    }
}

/// Why the toolchain at `path` stays by what its own directory shows: it is
/// no exact version, it changed since `cutoff_ms` (an added Rust target or
/// component only touches `lib/rustlib`), or it holds packages a new download
/// would not bring back. A directory that cannot be read counts as holding
/// them.
pub(super) fn kept_by_itself(rule: RuleId, path: &Path, cutoff_ms: u64) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    if exact_version(rule, &name).is_none() {
        return Some("not_an_exact_version".into());
    }
    let parts = rules::shallow_recency(&path.join("lib/rustlib"));
    let newest = rules::shallow_recency(path).map(|own| own.max(parts.unwrap_or(0)));
    if newest.is_none_or(|newest| newest >= cutoff_ms) {
        return Some("installed_or_changed_recently".into());
    }
    if rule == RuleId::NodeImage {
        match std::fs::read_dir(path.join("lib/node_modules")) {
            Ok(entries) => {
                for entry in entries {
                    let own = entry.is_ok_and(|entry| {
                        let name = entry.file_name();
                        name == "npm"
                            || name == "corepack"
                            || name.to_string_lossy().starts_with('.')
                    });
                    if !own {
                        return Some("holds_global_packages".into());
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Some(format!("global_packages_unknown: {error}")),
        }
    }
    None
}

/// Why the toolchain at `path` must stay, judged whole: by its own directory
/// and by `evidence`. Asked at discovery, and again with fresh evidence just
/// before a removal, since a build can start in between without changing it.
pub fn needed(rule: RuleId, path: &Path, cutoff_ms: u64, evidence: &Evidence) -> Option<String> {
    if let Some(reason) = kept_by_itself(rule, path, cutoff_ms) {
        return Some(reason);
    }
    let version = exact_version(rule, &path.file_name()?.to_string_lossy())?;
    // Open files are listed by their real path.
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    match (&evidence.pins, &evidence.open) {
        (Err(why), _) => Some(format!("pins_unknown: {why}")),
        (_, Cwds::Unknown(why)) => Some(format!("processes_unknown: {why}")),
        (Ok(pins), _) if names(pins, &version) => Some("named_by_a_pin".into()),
        (_, Cwds::Known(open))
            if open
                .iter()
                .any(|file| file.starts_with(path) || file.starts_with(&real)) =>
        {
            Some("in_use".into())
        }
        _ => None,
    }
}
