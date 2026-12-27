use super::*;

/// Whether `relative` is tracked in the checkout; `true` when Git cannot
/// tell (never write what might be a tracked file).
pub(super) fn is_tracked(checkout: &Path, relative: &str) -> bool {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(checkout)
        .args(["ls-files", "--error-unmatch", "--", relative])
        .env("GIT_OPTIONAL_LOCKS", "0");
    match crate::bounded_output::output_limited(&mut command, Duration::from_secs(2), 64 * 1024) {
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) => {
            output.status.success() || output.status.code() != Some(1)
        }
        _ => true,
    }
}
