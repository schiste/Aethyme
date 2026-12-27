//! Reading load and pressure figures.

use super::*;

#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
pub(super) fn load_far_above_cores(load_one_minute: f64, cores: usize) -> bool {
    load_one_minute > LOAD_PER_CORE_LIMIT * cores.max(1) as f64
}

/// The `avg10` value of the `some` line of a Linux PSI file.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn parse_psi_some_avg10(text: &str) -> Option<f64> {
    text.lines()
        .find(|line| line.starts_with("some "))?
        .split_whitespace()
        .find_map(|field| field.strip_prefix("avg10="))?
        .parse()
        .ok()
}

/// The first field of `/proc/loadavg`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn parse_loadavg(text: &str) -> Option<f64> {
    text.split_whitespace().next()?.parse().ok()
}
