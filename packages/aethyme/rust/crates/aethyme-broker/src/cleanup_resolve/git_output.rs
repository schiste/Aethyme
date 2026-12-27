//! Bounded Git output for recovery commands.

use super::*;

pub(super) fn run_recovery_git_output_limited(
    command: &mut Command,
    deadline: Instant,
    label: &str,
) -> Result<std::process::Output, String> {
    let (effective_deadline, budget) = recovery_git_budget(deadline)?;
    let result = crate::bounded_output::output_limited_in_owned_group(
        command,
        budget,
        MAX_RECOVERY_BUNDLE_METADATA_OUTPUT_BYTES,
    )
    .map_err(|error| format!("cannot run {label}: {error}"))?;
    let output = match result {
        crate::bounded_output::LimitedOutput::Completed(output) => output,
        crate::bounded_output::LimitedOutput::Deadline => {
            return Err(format!("{label} exceeded its Git deadline"));
        }
        crate::bounded_output::LimitedOutput::OutputLimit => {
            return Err(format!(
                "{label} output exceeded its {MAX_RECOVERY_BUNDLE_METADATA_OUTPUT_BYTES}-byte cap"
            ));
        }
    };
    if Instant::now() >= effective_deadline {
        return Err(format!("{label} exceeded its Git deadline"));
    }
    if !output.status.success() {
        return Err(format!(
            "{label} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output)
}

pub(super) fn run_recovery_git_output_with_input_limited(
    command: &mut Command,
    input: &[u8],
    deadline: Instant,
    label: &str,
) -> Result<std::process::Output, String> {
    let (effective_deadline, budget) = recovery_git_budget(deadline)?;
    let mut input_file =
        tempfile::tempfile().map_err(|error| format!("cannot prepare {label} input: {error}"))?;
    input_file
        .write_all(input)
        .and_then(|()| input_file.seek(std::io::SeekFrom::Start(0)).map(|_| ()))
        .map_err(|error| format!("cannot stage {label} input: {error}"))?;
    let result = crate::bounded_output::output_with_input_limited(
        command,
        input_file,
        budget,
        MAX_RECOVERY_BUNDLE_METADATA_OUTPUT_BYTES,
    )
    .map_err(|error| format!("cannot run {label}: {error}"))?;
    let output = match result {
        crate::bounded_output::LimitedOutput::Completed(output) => output,
        crate::bounded_output::LimitedOutput::Deadline => {
            return Err(format!("{label} exceeded its Git deadline"));
        }
        crate::bounded_output::LimitedOutput::OutputLimit => {
            return Err(format!(
                "{label} output exceeded its {MAX_RECOVERY_BUNDLE_METADATA_OUTPUT_BYTES}-byte cap"
            ));
        }
    };
    if Instant::now() >= effective_deadline {
        return Err(format!("{label} exceeded its Git deadline"));
    }
    if !output.status.success() {
        return Err(format!(
            "{label} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output)
}
