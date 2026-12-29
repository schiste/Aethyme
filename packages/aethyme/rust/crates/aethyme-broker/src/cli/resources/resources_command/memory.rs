//! `resources memory`: the memory guard's state, and continuing what it paused.

use super::*;

pub(super) fn resources_memory(parsed: &Parsed) -> Result<(), UsageError> {
    let resumed = match parsed.positional.get(1).map(String::as_str) {
        None => None,
        Some("resume") => Some(
            crate::memory_guard::resume_all()
                .map_err(|error| UsageError::Message(error.to_string()))?,
        ),
        Some(other) => {
            return Err(UsageError::Message(format!(
                "resources memory takes no argument or resume, not {other:?}"
            )));
        }
    };
    let status = crate::memory_guard::status();
    if parsed.json {
        let mut value = serde_json::json!(status);
        value["resumed"] = serde_json::json!(resumed);
        out!("{value}");
        return Ok(());
    }
    if let Some(count) = resumed {
        out!("Continued {count} process(es). Nothing is paused again for 10 minutes.");
    }
    print_status(&status);
    Ok(())
}

fn print_status(status: &crate::memory_guard::Status) {
    match status.available_pct {
        Some(pct) => out!("Memory available: {pct}%"),
        None => out!("Memory available: unknown"),
    }
    out!(
        "Watcher: {}",
        if status.watching {
            "running"
        } else {
            "not running (an agent's next command starts it on macOS)"
        }
    );
    if status.paused.is_empty() {
        out!("Paused: nothing");
        return;
    }
    out!("Paused:");
    for process in &status.paused {
        out!(
            "  {} (pid {}, {} MiB)",
            process.program,
            process.pid,
            process.footprint_mib
        );
    }
    out!("Continue them now: aethyme broker advanced resources memory resume");
}
