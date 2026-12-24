use super::*;

pub(super) fn shell_words(argv: &[String]) -> String {
    argv.iter()
        .map(|word| {
            if !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_./=:@,+%".contains(c))
            {
                word.clone()
            } else {
                format!("'{}'", word.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn print_plan_text(entry: &Entry, plan: &key::Plan) {
    let flavour = if plan.flavour.is_empty() {
        String::new()
    } else {
        format!(", flavour {}", plan.flavour)
    };
    println!(
        "{} ({}, {}, {}{flavour})",
        plan.name,
        scope_name(entry),
        serde_name(&plan.mode),
        serde_name(&plan.transport)
    );
    println!(
        "  copy: {} ({}), key {}",
        plan.copy.kind.as_str(),
        plan.copy.reason,
        plan.key_short
    );
    println!("  cwd: {}", plan.cwd.display());
    println!("  declared: {}", shell_words(&plan.resolution.declared));
    if plan.resolution.resolved {
        println!(
            "  resolved: {}  [{}]",
            shell_words(&plan.resolution.argv),
            serde_name(&plan.resolution.method)
        );
        if let Some(identity) = &plan.resolution.identity {
            println!(
                "  executable: {} ({} bytes)",
                identity.file.path.display(),
                identity.file.size
            );
            if let Some(shebang) = &identity.shebang {
                println!("  interpreter: #!{shebang}");
            }
        }
    } else {
        println!(
            "  resolved: no ({}): {}",
            plan.resolution.reason.unwrap_or("unresolved"),
            plan.resolution.message.as_deref().unwrap_or_default()
        );
    }
    for note in &plan.resolution.notes {
        println!("  note: {note}");
    }
}

pub(super) fn serde_name<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

pub(super) fn scope_name(entry: &Entry) -> String {
    serde_name(&entry.scope)
}
