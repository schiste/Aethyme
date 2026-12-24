//! Redacting a command line.

use super::*;

pub(super) fn redacted_command(
    provider: OperationProvider,
    args: &[String],
) -> Result<String, BrokerOpError> {
    let sensitive_flags = [
        "-m",
        "--message",
        "--body",
        "--body-file",
        "--title",
        "--notes",
        "--notes-file",
        "--description",
        "--token",
        "--password",
        "--client-secret",
        "--value",
        "-f",
        "-F",
        "--field",
        "--raw-field",
        "--input",
    ];
    // These two non-secret selectors are retained only for the exact
    // allowlisted review-thread GraphQL mutations. The body stays redacted.
    let retained_review_thread_fields = (provider == OperationProvider::Github)
        .then(|| crate::gh_ref_guard::review_thread_mutation_fields(args))
        .flatten()
        .map(|(_, indices)| indices);
    let mut redacted = vec![provider_executable(provider).to_string()];
    let mut hide_next = false;
    let mut pending: Option<fn(&str) -> String> = None;
    for (index, arg) in args.iter().enumerate() {
        if hide_next {
            if retained_review_thread_fields.is_some_and(|fields| fields.contains(&index)) {
                redacted.push(arg.clone());
            } else if retained_review_thread_fields.is_some() && arg.starts_with("body=") {
                // Keep the GraphQL field name so a journaled reply remains
                // parseable for lock-scope recovery, while dropping its text.
                redacted.push("body=[REDACTED]".into());
            } else {
                redacted.push("[REDACTED]".into());
            }
            hide_next = false;
            continue;
        }
        if let Some(redact) = pending.take() {
            redacted.push(redact(arg));
            continue;
        }
        if provider == OperationProvider::Git && (arg == "-c" || arg == "--config-env") {
            redacted.push(arg.clone());
            pending = Some(redact_config_assignment);
        } else if provider == OperationProvider::Git && arg.starts_with("--config-env=") {
            let assignment = &arg["--config-env=".len()..];
            redacted.push(format!(
                "--config-env={}",
                redact_config_assignment(assignment)
            ));
        } else if provider == OperationProvider::Git && arg.starts_with("-c") {
            redacted.push(format!("-c{}", redact_config_assignment(&arg[2..])));
        } else if provider == OperationProvider::Github && (arg == "-H" || arg == "--header") {
            redacted.push(arg.clone());
            pending = Some(redact_header);
        } else if provider == OperationProvider::Github && arg.starts_with("--header=") {
            redacted.push(format!(
                "--header={}",
                redact_header(&arg["--header=".len()..])
            ));
        } else if provider == OperationProvider::Github && arg.starts_with("-H") {
            redacted.push(format!("-H{}", redact_header(&arg[2..])));
        } else if sensitive_flags.contains(&arg.as_str()) {
            redacted.push(arg.clone());
            hide_next = true;
        } else if sensitive_flags
            .iter()
            .any(|flag| arg.starts_with(&format!("{flag}=")))
        {
            let flag = arg.split('=').next().unwrap_or(arg);
            redacted.push(format!("{flag}=[REDACTED]"));
        } else if arg.contains("://") && arg.contains('@') {
            redacted.push("[REDACTED_URL]".into());
        } else {
            redacted.push(arg.clone());
        }
    }
    Ok(serde_json::to_string(&redacted)?)
}
