//! Errors, JSON and sizes as the subcommands print them.

use super::*;

pub(super) fn json_requested(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--json")
}

pub(super) fn report_error(json: bool, code: &str, message: &str, exit: u8) -> u8 {
    if json {
        println!(
            "{}",
            json!({"schema": ERROR_SCHEMA, "code": code, "message": message})
        );
    } else {
        eprintln!("aethyme transcripts: {message}");
    }
    exit
}

pub(super) fn print_json(value: &impl serde::Serialize) {
    match serde_json::to_string_pretty(value) {
        Ok(text) => println!("{text}"),
        Err(error) => eprintln!("aethyme transcripts: cannot render JSON: {error}"),
    }
}

pub(super) fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
