//! Which installed binaries a worker should run.

use super::*;

/// Resolve only the router and paired engine that belong to this running
/// installation. Never fall back to PATH: the detached process must be the
/// exact broker runtime that recorded the request.
pub(in super::super) fn artifact_worker_binaries() -> Option<(PathBuf, PathBuf)> {
    let running = running_worker_binaries()?;
    let Some(installed) = crate::update::managed_installed_pair(&running.0) else {
        return Some(running);
    };
    Some(newer_installed_pair(
        running,
        installed,
        env!("CARGO_PKG_VERSION"),
        worker_binary_version,
    ))
}

/// A continuation that outlives an update must hand its successor to the
/// installed build, or a repository whose work never idles keeps its chain on
/// the version it started with. The installed pair replaces the running one
/// only when its banner parses to a strictly newer semantic version, so a
/// rollback or an unreadable banner never launches an older or unknown build
/// (a newer binary may migrate the broker database; an older one must not
/// open it).
pub(in super::super) fn newer_installed_pair(
    running: (PathBuf, PathBuf),
    installed: (PathBuf, PathBuf),
    running_version: &str,
    probe: impl Fn(&Path) -> Option<String>,
) -> (PathBuf, PathBuf) {
    let installed_version = probe(&installed.0)
        .as_deref()
        .and_then(crate::install_health::build_identity)
        .and_then(|identity| identity.split_whitespace().next().map(str::to_string))
        .and_then(|version| semver::Version::parse(&version).ok());
    let running_version = semver::Version::parse(running_version).ok();
    match (installed_version, running_version) {
        (Some(installed_version), Some(running_version)) if installed_version > running_version => {
            installed
        }
        _ => running,
    }
}

/// Record that a detached worker launch chose a newer installed binary than
/// the one running now.
pub(in super::super) fn note_continuation_upgrade(router: &Path) {
    let running = std::env::current_exe()
        .ok()
        .and_then(|path| std::fs::canonicalize(path).ok());
    if running.is_some_and(|running| running != router) {
        crate::phase_telemetry::add("gc_continuation_upgraded", Duration::ZERO);
    }
}

pub(in super::super) fn running_worker_binaries() -> Option<(PathBuf, PathBuf)> {
    let executable = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    let installation = crate::update::detect_installation(&executable);
    if installation.method == crate::update::InstallationMethod::Unknown {
        return None;
    }
    if installation.method == crate::update::InstallationMethod::ManualArchive
        && executable.components().any(|component| {
            matches!(component, Component::Normal(name) if name == "target" || name == "deps")
        })
    {
        return None;
    }
    let router = std::fs::canonicalize(installation.router_path).ok()?;
    let engine = std::fs::canonicalize(installation.engine_path?).ok()?;
    if router != executable
        || router.parent().is_none()
        || router.parent() != engine.parent()
        || !engine.is_file()
    {
        return None;
    }
    Some((router, engine))
}
