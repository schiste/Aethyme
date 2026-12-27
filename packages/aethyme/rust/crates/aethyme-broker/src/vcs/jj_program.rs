//! Finding the jj program and running it within a deadline.

use super::*;

/// A `Command` for `jj`: the one on `PATH` when there is one, otherwise
/// the first installed fallback ([`resolve_jj_program`]). Every broker JJ
/// command starts from here.
pub(crate) fn jj_command() -> Command {
    Command::new(resolve_jj_program(
        std::env::var_os("PATH").as_deref(),
        JJ_FALLBACK_PROGRAMS,
    ))
}

/// `jj` (resolved through `path` by the operating system, as before) when
/// an executable `jj` is in one of `path`'s directories, otherwise the
/// first executable of `fallbacks`, otherwise `jj` so the spawn fails as it
/// always did.
pub(crate) fn resolve_jj_program(
    path: Option<&std::ffi::OsStr>,
    fallbacks: &[&str],
) -> std::path::PathBuf {
    fn executable(candidate: &Path) -> bool {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt as _;
        fs::metadata(candidate).is_ok_and(|metadata| {
            #[cfg(unix)]
            let runnable = metadata.permissions().mode() & 0o111 != 0;
            #[cfg(not(unix))]
            let runnable = true;
            metadata.is_file() && runnable
        })
    }
    let on_path = path
        .into_iter()
        .flat_map(std::env::split_paths)
        .any(|directory| executable(&directory.join("jj")));
    if on_path {
        return "jj".into();
    }
    fallbacks
        .iter()
        .map(std::path::PathBuf::from)
        .find(|candidate| executable(candidate))
        .unwrap_or_else(|| "jj".into())
}

/// [`run_jj`] killed after `limit`.
pub(crate) fn run_jj_within(
    repository_root: &Path,
    args: &[&str],
    limit: Duration,
) -> Result<String, String> {
    let _span = crate::phase_telemetry::span("jj_command");
    let mut command = jj_command();
    command.args(args).current_dir(repository_root);
    let timed = std::env::var_os("JJ_LOG").is_none();
    if timed {
        command.env("JJ_LOG", crate::jj_lock_phases::LOG_FILTER);
    }
    let output = crate::bounded_output::output_within(&mut command, limit)
        .map_err(|error| format!("could not run jj {}: {error}", args.join(" ")))?
        .ok_or_else(|| {
            format!(
                "jj {} exceeded its {} s command limit",
                args.join(" "),
                limit.as_secs()
            )
        })?;
    let mut stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if timed {
        let day_micros = 24 * 3_600 * 1_000_000;
        let now = u64::try_from(crate::clock::epoch_ms()).unwrap_or(0) * 1_000 % day_micros;
        stderr = crate::jj_lock_phases::record_and_strip(&stderr, now);
    }
    if !output.status.success() {
        return Err(format!(
            "jj {} failed ({}): {}",
            args.join(" "),
            output.status,
            stderr.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string())
}

pub(super) fn jj_is_available() -> bool {
    let _span = crate::phase_telemetry::span("jj_capability_check");
    let mut command = jj_command();
    command.arg("--version").stdout(std::process::Stdio::null());
    crate::bounded_output::output_within(&mut command, Duration::from_secs(2))
        .ok()
        .flatten()
        .is_some_and(|output| output.status.success())
}
