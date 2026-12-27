//! Deadlines of bundle commands and writing the bundle.

use super::*;

pub(super) fn recovery_bundle_deadline() -> Result<Instant, String> {
    let requested = Instant::now()
        .checked_add(crate::git::git_timeout())
        .ok_or_else(|| "recovery bundle deadline overflow".to_owned())?;
    Ok(crate::git::active_git_deadline().map_or(requested, |active| active.min(requested)))
}

pub(super) fn recovery_git_budget(deadline: Instant) -> Result<(Instant, Duration), String> {
    let effective_deadline =
        crate::git::active_git_deadline().map_or(deadline, |active| active.min(deadline));
    let remaining = effective_deadline
        .saturating_duration_since(Instant::now())
        .min(crate::git::git_timeout());
    if remaining.is_zero() {
        return Err("recovery bundle Git deadline expired".into());
    }
    Ok((effective_deadline, remaining))
}

pub(super) fn stream_recovery_command_stdout(
    command: &mut Command,
    writer: &mut std::fs::File,
    max_bundle_bytes: u64,
    deadline: Instant,
) -> Result<u64, String> {
    let (effective_deadline, budget) = recovery_git_budget(deadline)?;
    let output = crate::bounded_output::stream_stdout_to_writer_limited_in_owned_group(
        command,
        budget,
        max_bundle_bytes,
        MAX_RECOVERY_BUNDLE_STDERR_BYTES,
        writer,
    )
    .map_err(|error| format!("cannot stream recovery bundle output: {error}"))?;
    match output {
        crate::bounded_output::LimitedStreamOutput::Completed {
            status,
            stdout_bytes,
            stderr,
        } => {
            if Instant::now() >= effective_deadline {
                return Err("recovery bundle Git deadline expired".into());
            }
            if !status.success() {
                return Err(format!(
                    "Git bundle command failed: {}",
                    String::from_utf8_lossy(&stderr).trim()
                ));
            }
            if stdout_bytes == 0 {
                return Err("Git bundle command produced an empty bundle".into());
            }
            Ok(stdout_bytes)
        }
        crate::bounded_output::LimitedStreamOutput::Deadline => {
            Err("Git bundle command exceeded its deadline; source checkout retained".into())
        }
        crate::bounded_output::LimitedStreamOutput::StdoutLimit => Err(format!(
            "Git bundle exceeded its hard {max_bundle_bytes}-byte cap; source checkout retained and bounded partial archive kept"
        )),
        crate::bounded_output::LimitedStreamOutput::StderrLimit => Err(format!(
            "Git bundle stderr exceeded its {MAX_RECOVERY_BUNDLE_STDERR_BYTES}-byte cap; source checkout retained"
        )),
    }
}

pub(super) fn write_recovery_bundle_to_file(
    checkout: &GitRepo,
    excluded: &[String],
    additional_roots: &[String],
    max_bundle_bytes: u64,
    deadline: Instant,
    file: &mut std::fs::File,
) -> Result<u64, String> {
    let mut command = crate::git::git_command();
    command
        // Recovery runs alongside live agents; avoid Git's automatic packing
        // parallelism and bound its delta search/cache memory.
        .args([
            "-c",
            "pack.threads=1",
            "-c",
            "pack.windowMemory=32m",
            "-c",
            "pack.deltaCacheSize=16m",
        ])
        .args(["bundle", "create", "-", "HEAD"])
        .args(additional_roots.iter().map(String::as_str))
        .arg("--not")
        .args(excluded.iter().map(String::as_str))
        .current_dir(checkout.root())
        .env("GIT_OPTIONAL_LOCKS", "0");
    stream_recovery_command_stdout(&mut command, file, max_bundle_bytes, deadline)
}
