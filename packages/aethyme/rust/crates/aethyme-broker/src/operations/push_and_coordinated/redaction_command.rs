//! Redacting a command line.

use super::redaction_clusters::{is_api, leading_switches};
use super::redaction_urls::redact_query;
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
    if provider == OperationProvider::Github
        && let Some(mut setting) = redacted_setting(args)
    {
        setting.insert(0, provider_executable(provider).to_string());
        return Ok(serde_json::to_string(&setting)?);
    }
    // These two non-secret selectors are retained only for the exact
    // allowlisted review-thread GraphQL mutations. The body stays redacted.
    let retained_review_thread_fields = (provider == OperationProvider::Github)
        .then(|| crate::gh_ref_guard::review_thread_mutation_fields(args))
        .flatten()
        .map(|(_, indices)| indices);
    let mut redacted = vec![provider_executable(provider).to_string()];
    let api = provider == OperationProvider::Github && is_api(args);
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
        // `-if token=x`: judge what follows the switches as its own flag,
        // then put the switches back in front of it.
        let bundled = (provider == OperationProvider::Github)
            .then(|| leading_switches(args, arg))
            .flatten();
        if bundled.as_ref().is_some_and(|(_, rest)| rest.is_empty()) {
            redacted.push(arg.clone());
            continue;
        }
        let arg = bundled.as_ref().map_or(arg, |(_, rest)| rest);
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
        } else if api && (arg == "-H" || arg == "--header") {
            redacted.push(arg.clone());
            pending = Some(redact_header);
        } else if api && arg.starts_with("--header=") {
            redacted.push(format!(
                "--header={}",
                redact_header(&arg["--header=".len()..])
            ));
        } else if api && arg.starts_with("-H") {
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
        } else if provider == OperationProvider::Github
            && let Some((flag, attached)) = short_text_flag(args, arg)
        {
            hide_next = attached.is_empty();
            redacted.push(if hide_next {
                flag.to_string()
            } else {
                hidden_value(flag, attached)
            });
        } else if arg.contains("://") && arg.contains('@') {
            redacted.push("[REDACTED_URL]".into());
        } else if arg.contains('?') && (api || arg.contains("://")) {
            redacted.push(redact_query(arg));
        } else {
            redacted.push(arg.clone());
        }
        if let Some((switches, _)) = bundled
            && let Some(last) = redacted.last_mut()
            && let Some(flag) = last.strip_prefix('-')
        {
            *last = format!("{switches}{flag}");
        }
    }
    Ok(serde_json::to_string(&redacted)?)
}
