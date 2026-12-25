//! Help text and value formatting.

use super::*;

pub(super) const USAGE: &str =
    "aethyme storage janitor — tiered cleanup of regenerable host caches and
idle agent scratch, and a cleanup turn for each recorded repository
without a cleanup service of its own

  janitor plan [--json]           what a pass would remove now, per rule (no deletion)
  janitor run [--dry-run] [--scheduled] [--json]
                                  one pass; --scheduled applies the cheap-tick
                                  cadence (the service runs this)
  janitor status [--json]         the receipt: last tick, last pass, cadence state
  janitor service plan|status [--json]
  janitor service install --confirm <digest> [--json]
  janitor service activate|deactivate|uninstall --confirm <digest> [--json]
  janitor service refresh [--json]
                                  the opt-in macOS LaunchAgent com.aethyme.host-janitor
                                  (every 1800 s), pinned to the installer-managed runtime

Policy: defaults, overridden by <host state>/janitor.toml.
";

pub(super) fn print_json(value: &serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
    );
}

/// The CLI shows at most this many candidates and skips (totals stay exact).
pub(super) const CLI_LIST_LIMIT: usize = 200;

pub(super) fn human(bytes: u64) -> String {
    crate::storage_ledger::check::human(bytes)
}

pub(super) fn optional_human(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "unknown".into(), human)
}
