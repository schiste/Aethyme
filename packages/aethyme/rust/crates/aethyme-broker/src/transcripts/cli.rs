//! `aethyme transcripts`: the command group.
//!
//! `--json` prints one object whose `schema` names its shape
//! (`aethyme.transcripts-<command>/v1`); a refusal is
//! `aethyme.transcripts-error/v1` with `code` and `message`.

use super::agents::SystemAgents;
use super::config::{self, SettingsChange};
use super::open_files::{OpenFiles, SystemProbe};
use super::providers::Provider;
use super::run::{self, OPEN_LISTING_MAX_AGE, Options, Probes};
use super::{Environment, TranscriptsConfig};
use crate::exit_status;
use serde_json::{Value, json};

mod archive;
mod flags;
mod output;
mod settings;
mod status;

use archive::print_pass;
use archive::run_archive;
use archive::run_restore;
use flags::check_flags;
pub(crate) use flags::parse_settings_flags;
use output::human_bytes;
use output::json_requested;
use output::print_json;
use output::report_error;
use settings::load_config;
use settings::run_settings;
use status::run_list;
use status::run_status;

pub const ERROR_SCHEMA: &str = "aethyme.transcripts-error/v1";

pub const LIST_SCHEMA: &str = "aethyme.transcripts-list/v1";

pub const RESTORE_SCHEMA: &str = "aethyme.transcripts-restore/v1";

pub const SETTINGS_SCHEMA: &str = "aethyme.transcripts-settings/v1";

pub const USAGE: &str = "\
aethyme transcripts — archive closed agent transcripts (on by default)

A transcript inactive for more than archive_after_inactive_days (default 3;
for Claude Code archive_after_inactive_days_claude, default 14) is
archived. Its last activity is the newest of its modification time, the
timestamp of its last record, and the last activity of any broker session
linked to it. It must also be open in no process, have every linked broker
session closed with its checkout gone, and (Claude Code) have no running
claude process for its project or session. It is compressed with zstd,
verified by SHA-256, and moved. Codex transcripts go to
<codex home>/archived_sessions/<name>.jsonl.zst, which `codex unarchive`
and `codex resume` read natively. Claude Code transcripts go under
<host state>/transcripts/claude/; restore them with `transcripts restore`.
Settings: <host state>/transcripts/settings.toml, [transcripts] archive,
archive_after_inactive_days, archive_after_inactive_days_claude (the older
archive_after_days names are still read), providers (\"codex\",
\"claude\"; default both), codex_home, claude_home, repositories,
bytes_per_second, free_space_floor_bytes. Without the file, or without
archive in it, archiving is on; the background worker then waits 24 hours
after `aethyme broker status` first shows the notice
transcripts.archiving-default-on (enable or a manual archive --apply skips
the wait). Nothing is listed or moved while archive = false.

Usage:
  aethyme transcripts status [--json]
      Settings and where `enabled` came from (enabled_source), the first-run
      wait, archived files and bytes before/after compression, bytes an
      archive pass could reclaim now, lifetime counters, the last run.
  aethyme transcripts list [--json]
      Archived transcripts, and the ones a pass would archive or skip (with
      the reason for each skip).
  aethyme transcripts archive --dry-run|--apply [--json]
      Print what would move, or archive it now (largest first, paced). The
      background worker runs the same pass while archiving is on.
  aethyme transcripts restore <session-id|path> [--json]
      Decompress an archived transcript back to where it came from,
      verifying its SHA-256, then remove the archive. When a newer transcript
      exists at that path, the result is the archive followed by it.
  aethyme transcripts enable [--after-inactive-days <n>] [--providers codex,claude] [--json]
  aethyme transcripts disable [--json]
      Turn archiving on or off explicitly (--after-days is an alias of
      --after-inactive-days). Writes only the settings file above.
";

/// The command group's entry point.
pub fn run(args: &[String]) -> u8 {
    let Some((command, rest)) = args.split_first() else {
        print!("{USAGE}");
        return exit_status::USAGE;
    };
    // Help anywhere answers help and does nothing else.
    if command == "help" || args.iter().any(|arg| arg == "-h" || arg == "--help") {
        print!("{USAGE}");
        return exit_status::SUCCESS;
    }
    let json = json_requested(rest);
    let Some(environment) = Environment::from_process() else {
        return report_error(
            json,
            "host_state_unavailable",
            "the host state directory cannot be resolved (HOME is unset)",
            exit_status::ENVIRONMENT,
        );
    };
    match command.as_str() {
        "status" => run_status(&environment, rest, json),
        "list" => run_list(&environment, rest, json),
        "archive" => run_archive(&environment, rest, json),
        "restore" => run_restore(&environment, rest, json),
        "enable" => run_settings(&environment, rest, json, true),
        "disable" => run_settings(&environment, rest, json, false),
        other => report_error(
            json,
            "usage",
            &format!("unknown subcommand {other:?}; see `aethyme transcripts --help`"),
            exit_status::USAGE,
        ),
    }
}
