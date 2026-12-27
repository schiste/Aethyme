//! Reading the process table and memory figures.

use super::{PS_LIMIT, ProcessRow};
use std::process::Command;
use std::time::Duration;

/// One `ps` snapshot of every process: shared by all environments sampled in
/// a tick, so the cost is one process per tick, not one per environment.
pub fn process_table() -> Result<Vec<ProcessRow>, String> {
    let mut command = Command::new(crate::system_programs::ps());
    // `ps` formats numbers per locale: `0,0` under a decimal-comma locale
    // would make every row unparseable.
    command
        .args(["-A", "-o", "pid=,pgid=,rss=,%cpu="])
        .env("LC_ALL", "C");
    let output = match crate::bounded_output::output_limited(
        &mut command,
        Duration::from_secs(10),
        PS_LIMIT,
    )
    .map_err(|error| format!("ps: {error}"))?
    {
        crate::bounded_output::LimitedOutput::Completed(output) if output.status.success() => {
            output
        }
        _ => return Err("ps did not complete".into()),
    };
    Ok(parse_process_table(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

pub fn parse_process_table(text: &str) -> Vec<ProcessRow> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some(ProcessRow {
                pid: fields.next()?.parse().ok()?,
                pgid: fields.next()?.parse().ok()?,
                rss_bytes: fields.next()?.parse::<u64>().ok()?.checked_mul(1024)?,
                cpu_pct: fields.next()?.parse().ok()?,
            })
        })
        .collect()
}

/// `docker stats` memory such as `123.4MiB / 7.6GiB` -> bytes of the left side.
/// IEC units (`KiB`, Docker) are powers of 1024; SI units (`kB`, `MB`,
/// Podman) are powers of 1000.
pub fn parse_mem_usage(text: &str) -> Option<u64> {
    let used = text.split('/').next()?.trim();
    let split = used.find(|c: char| c.is_ascii_alphabetic())?;
    let (number, unit) = used.split_at(split);
    let number: f64 = number.trim().parse().ok()?;
    let factor: f64 = match unit.trim() {
        "B" => 1.0,
        "KiB" => 1024.0,
        "MiB" => 1024.0_f64.powi(2),
        "GiB" => 1024.0_f64.powi(3),
        "TiB" => 1024.0_f64.powi(4),
        "kB" | "KB" => 1000.0,
        "MB" => 1000.0_f64.powi(2),
        "GB" => 1000.0_f64.powi(3),
        "TB" => 1000.0_f64.powi(4),
        _ => return None,
    };
    Some((number * factor) as u64)
}
