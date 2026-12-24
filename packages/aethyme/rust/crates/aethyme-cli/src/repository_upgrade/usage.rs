//! `aethyme upgrade` usage text.

use super::*;

pub(super) fn print_usage() {
    println!("Usage:");
    println!(
        "  aethyme upgrade plan [--repo <path>] [--local-only] [--resolution-file <path>] [--diff|--json]"
    );
    println!(
        "  aethyme upgrade apply [--repo <path>] [--local-only] [--resolution-file <path>] --confirm <plan-sha256> [--json]"
    );
    println!("  aethyme upgrade recover [--repo <path>] --plan <plan-sha256> [--json]");
}
