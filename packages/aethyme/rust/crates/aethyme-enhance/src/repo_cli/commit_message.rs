//! The commit message template and lint commands.

use super::*;

pub(in crate::repo_cli) fn run_commit_message_template(rest: &[String]) -> u8 {
    let parsed = match parse_args(rest, &[], &["--type", "--scope"]) {
        Ok(parsed) => parsed,
        Err(message) => return usage_error(&message),
    };
    if let Some(extra) = parsed.positionals.first() {
        return usage_error(&format!("Got unexpected extra argument ({extra})"));
    }
    let commit_type = parsed.last_option("--type").unwrap_or("fix");
    if hygiene::commit_policy(commit_type).is_none() {
        let quoted: Vec<String> = hygiene::COMMIT_POLICIES
            .iter()
            .map(|policy| format!("'{}'", policy.commit_type))
            .collect();
        return usage_error(&format!(
            "Invalid value for '--type': '{commit_type}' is not one of {}.",
            quoted.join(", ")
        ));
    }
    let scope = parsed.last_option("--scope").unwrap_or("scope");
    // Python: click.echo(template, nl=False) — template carries its own
    // trailing newline.
    print!("{}", hygiene::default_template(commit_type, scope));
    0
}

pub(in crate::repo_cli) fn run_lint_commit_message(rest: &[String]) -> u8 {
    let parsed = match parse_args(rest, &["--json-output"], &["--message"]) {
        Ok(parsed) => parsed,
        Err(message) => return usage_error(&message),
    };
    let message_path = parsed.positionals.first();
    let inline_message = parsed.last_option("--message");
    if let Some(raw) = message_path {
        let path = PathBuf::from(raw);
        if !path.exists() {
            return usage_error(&format!(
                "Invalid value for 'MESSAGE_PATH': File '{raw}' does not exist."
            ));
        }
        if path.is_dir() {
            return usage_error(&format!(
                "Invalid value for 'MESSAGE_PATH': File '{raw}' is a directory."
            ));
        }
    }
    if message_path.is_some() && inline_message.is_some() {
        return runtime_error("Provide either MESSAGE_PATH or --message, not both.");
    }
    let message = if let Some(raw) = message_path {
        match std::fs::read_to_string(raw) {
            Ok(text) => text,
            Err(e) => return runtime_error(&format!("{raw}: {e}")),
        }
    } else if let Some(inline) = inline_message {
        inline.to_string()
    } else {
        use std::io::Read;
        let mut buffer = String::new();
        if let Err(e) = std::io::stdin().read_to_string(&mut buffer) {
            return runtime_error(&format!("stdin: {e}"));
        }
        buffer
    };

    let result = hygiene::lint_commit_message(&message);
    let ok = result.get("ok").map(Value::truthy).unwrap_or(false);
    if parsed.has_flag("--json-output") {
        println!("{}", pyjson::dumps_indent2(&result));
        return if ok { 0 } else { 1 };
    }

    println!("Valid: {}", if ok { "yes" } else { "no" });
    if let Some(subject @ Value::Object(_)) = result.get("subject") {
        println!(
            "Type: {}",
            subject.get("type").unwrap_or(&Value::Null).py_str()
        );
        println!("Scope: {}", {
            let scope = subject.get("scope").cloned().unwrap_or(Value::Null);
            if scope.truthy() {
                scope.py_str()
            } else {
                "none".to_string()
            }
        });
        println!(
            "Summary: {}",
            subject.get("summary").unwrap_or(&Value::Null).py_str()
        );
    }
    println!(
        "Body required: {}",
        if result
            .get("body_required")
            .map(Value::truthy)
            .unwrap_or(false)
        {
            "yes"
        } else {
            "no"
        }
    );
    let recognized = join_str_list(result.get("recognized_sections"));
    println!(
        "Sections: {}",
        if recognized.is_empty() {
            "none".to_string()
        } else {
            recognized
        }
    );
    if let Some(candidates) = result.get("memory_candidates").and_then(Value::as_array) {
        if !candidates.is_empty() {
            println!("Memory candidates:");
            for candidate in candidates {
                println!(
                    "- {}: {}",
                    candidate.get("type").unwrap_or(&Value::Null).py_str(),
                    candidate.get("summary").unwrap_or(&Value::Null).py_str(),
                );
            }
        }
    }
    if let Some(warnings) = result.get("warnings").and_then(Value::as_array) {
        if !warnings.is_empty() {
            println!("Warnings:");
            for warning in warnings {
                println!("- {}", warning.py_str());
            }
        }
    }
    if let Some(errors) = result.get("errors").and_then(Value::as_array) {
        if !errors.is_empty() {
            println!("Errors:");
            for error in errors {
                println!("- {}", error.py_str());
            }
            return 1;
        }
    }
    0
}
