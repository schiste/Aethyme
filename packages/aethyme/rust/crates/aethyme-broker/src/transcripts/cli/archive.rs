//! `transcripts archive` and `transcripts restore`.

use super::*;

pub(super) fn print_pass(pass: &run::RunReport) {
    println!(
        "eligible ({}, {}):",
        pass.eligible.len(),
        human_bytes(pass.eligible_bytes)
    );
    for transcript in &pass.eligible {
        println!(
            "  {} ({}) -> {}",
            transcript.path.display(),
            human_bytes(transcript.bytes),
            transcript.destination.display()
        );
    }
    for (reason, count) in &pass.skipped {
        println!("skipped ({reason}): {count}");
    }
    for example in &pass.skipped_examples {
        println!(
            "  {}: {}{}",
            example.reason.label(),
            example.path.display(),
            if example.detail.is_empty() {
                String::new()
            } else {
                format!(" ({})", example.detail)
            }
        );
    }
    for warning in &pass.warnings {
        println!("Warning: {warning}");
    }
}

pub(super) fn run_archive(environment: &Environment, rest: &[String], json: bool) -> u8 {
    if let Err(code) = check_flags(rest, &["--json", "--dry-run", "--apply"], json) {
        return code;
    }
    let apply = rest.iter().any(|arg| arg == "--apply");
    let dry_run = rest.iter().any(|arg| arg == "--dry-run");
    if apply == dry_run {
        return report_error(
            json,
            "usage",
            "pass exactly one of --dry-run or --apply",
            exit_status::USAGE,
        );
    }
    let config = match load_config(environment, json) {
        Ok(config) => config,
        Err(code) => return code,
    };
    if !config.archive {
        return report_error(
            json,
            "disabled",
            "transcript archiving is disabled on this host; next: aethyme transcripts enable",
            exit_status::REFUSED,
        );
    }
    if apply {
        // Archiving by hand lifts the first-run wait for the worker too.
        if let Some(warning) = run::acknowledge_manual_apply(environment, super::super::now_ms()) {
            eprintln!("aethyme transcripts: Warning: {warning}");
        }
    }
    let mut open_files = OpenFiles::new(SystemProbe, OPEN_LISTING_MAX_AGE);
    let mut agents = SystemAgents;
    let mut probes = Probes {
        open_files: &mut open_files,
        agents: &mut agents,
    };
    let pass = match run::run_pass(
        environment,
        &config,
        Options {
            apply,
            budget: None,
        },
        &mut probes,
        &mut super::super::archive::NoHooks,
        super::super::now_ms(),
    ) {
        Ok(pass) => pass,
        Err(error) => {
            return report_error(json, "archive_failed", &error, exit_status::ENVIRONMENT);
        }
    };
    if pass.lock == "busy" {
        return report_error(
            json,
            "busy",
            "another archive run holds the lock; retry when it finishes",
            exit_status::ENVIRONMENT,
        );
    }
    if json {
        print_json(&pass);
        return exit_status::SUCCESS;
    }
    if apply {
        println!(
            "archived {} transcripts: {} -> {}{}",
            pass.archived.len(),
            human_bytes(pass.bytes_in),
            human_bytes(pass.bytes_out),
            if pass.resumed > 0 {
                format!(" ({} finished from an interrupted run)", pass.resumed)
            } else {
                String::new()
            }
        );
    } else {
        println!("dry run: nothing was moved");
    }
    print_pass(&pass);
    exit_status::SUCCESS
}

pub(super) fn run_restore(environment: &Environment, rest: &[String], json: bool) -> u8 {
    let positional = match check_flags(rest, &["--json"], json) {
        Ok(positional) => positional,
        Err(code) => return code,
    };
    let [key] = positional.as_slice() else {
        return report_error(
            json,
            "usage",
            "restore takes one agent session id or path",
            exit_status::USAGE,
        );
    };
    let config = match load_config(environment, json) {
        Ok(config) => config,
        Err(code) => return code,
    };
    let mut open_files = OpenFiles::new(SystemProbe, OPEN_LISTING_MAX_AGE);
    let mut agents = SystemAgents;
    let mut probes = Probes {
        open_files: &mut open_files,
        agents: &mut agents,
    };
    match run::restore(environment, &config, key, &mut probes) {
        Ok(restored) => {
            if json {
                print_json(&json!({"schema": RESTORE_SCHEMA, "restored": restored}));
            } else {
                for item in &restored {
                    println!(
                        "restored {} ({}, SHA-256 {}{})",
                        item.original.display(),
                        human_bytes(item.bytes),
                        item.sha256,
                        if item.hash_checked {
                            ", matches the index"
                        } else {
                            "; zstd checksum verified, no index row"
                        }
                    );
                    if item.already_restored {
                        println!(
                            "  it was already restored by an interrupted run; only the cleanup ran"
                        );
                    }
                    if let Some(backup) = &item.fragment_backup_kept {
                        println!(
                            "  Warning: the newer transcript changed during the restore; its previous copy is kept at {}",
                            backup.display()
                        );
                    }
                    if item.merged_fragment_bytes > 0 {
                        println!(
                            "  a newer transcript at that path ({}) was appended after the archived content",
                            human_bytes(item.merged_fragment_bytes)
                        );
                    }
                }
            }
            exit_status::SUCCESS
        }
        Err(error) => report_error(json, "restore_refused", &error, exit_status::REFUSED),
    }
}
