use super::*;

pub(super) fn valid_entry_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

pub(super) fn print_text(report: &Report, wiring: &Wiring) {
    println!(
        "front-door wiring ({}): endpoint 127.0.0.1:{}, token delivery {}",
        report.mode, report.port, report.token_delivery
    );
    for file in &report.files {
        println!(
            "{} {}: {}{}",
            file.agent,
            file.file.display(),
            file.state,
            file.detail
                .as_deref()
                .map(|detail| format!(" ({detail})"))
                .unwrap_or_default()
        );
        for change in &file.changes {
            println!(
                "  {} {}: {}{}",
                change.entry,
                change.action,
                change.state,
                change
                    .reason
                    .map(|reason| format!(" ({reason})"))
                    .unwrap_or_default()
            );
        }
        if let Some(backup) = &file.backup {
            println!("  backup: {}", backup.display());
        }
        if !file.diff.is_empty() {
            println!("{}", file.diff.trim_end());
        }
    }
    if report.mode == "check" && report.changed > 0 {
        println!("Nothing was written. Re-run with --apply to write exactly the diff above.");
    }
    if wiring.literal_token.is_none() {
        println!(
            "The entries read ${TOKEN_ENV}: export it where the agent starts, for example \
             `export {TOKEN_ENV}=$(cat \"$(aethyme mcp front-door token path)\")`."
        );
    }
    println!(
        "Start the front door with `aethyme mcp front-door start`; changed entries apply at the next agent start."
    );
}
