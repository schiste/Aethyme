//! `transcripts status` and `transcripts list`.

use super::*;

pub(super) fn run_status(environment: &Environment, rest: &[String], json: bool) -> u8 {
    if let Err(code) = check_flags(rest, &["--json"], json) {
        return code;
    }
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
    let status = match run::status(environment, &config, &mut probes) {
        Ok(status) => status,
        Err(error) => return report_error(json, "status_failed", &error, exit_status::ENVIRONMENT),
    };
    if json {
        print_json(&status);
        return exit_status::SUCCESS;
    }
    println!(
        "transcript archiving: {} ({})",
        if status.enabled {
            "enabled"
        } else {
            "disabled"
        },
        match status.enabled_source {
            super::super::EnabledSource::Default => "default",
            super::super::EnabledSource::Settings => "settings file",
        }
    );
    println!("  settings: {}", status.settings_file.display());
    if status.enabled {
        let providers: Vec<&str> = config.providers.iter().map(|p| p.label()).collect();
        println!(
            "  providers: {}; archive after {} inactive days (Claude Code: {} inactive days)",
            providers.join(", "),
            config.archive_after_inactive_days,
            config.archive_after_inactive_days_claude
        );
        for line in super::super::first_run::status_lines(&status.first_run) {
            println!("{line}");
        }
    }
    println!(
        "  archived: {} files, {} before compression, {} now",
        status.archived_files,
        human_bytes(status.archived_bytes_before),
        human_bytes(status.archived_bytes_after)
    );
    if status.enabled {
        println!(
            "  reclaimable now: {} in {} files",
            human_bytes(status.reclaimable_now_bytes),
            status.eligible_now
        );
        for (reason, count) in &status.skipped_now {
            println!("  skipped now ({reason}): {count}");
        }
    } else {
        println!("  next: aethyme transcripts enable");
    }
    for warning in &status.warnings {
        println!("  Warning: {warning}");
    }
    exit_status::SUCCESS
}

pub(super) fn run_list(environment: &Environment, rest: &[String], json: bool) -> u8 {
    if let Err(code) = check_flags(rest, &["--json"], json) {
        return code;
    }
    let config = match load_config(environment, json) {
        Ok(config) => config,
        Err(code) => return code,
    };
    let archived = match run::archived_rows(environment, &config) {
        Ok(rows) => rows,
        Err(error) => {
            return report_error(json, "index_unreadable", &error, exit_status::ENVIRONMENT);
        }
    };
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
            apply: false,
            budget: None,
        },
        &mut probes,
        &mut super::super::archive::NoHooks,
        super::super::now_ms(),
    ) {
        Ok(pass) => pass,
        Err(error) => return report_error(json, "list_failed", &error, exit_status::ENVIRONMENT),
    };
    if json {
        print_json(&json!({
            "schema": LIST_SCHEMA,
            "enabled": config.archive,
            "archived": archived,
            "archived_bytes_before": archived.iter().map(|row| row.bytes_in).sum::<u64>(),
            "archived_bytes_after": archived.iter().map(|row| row.bytes_out).sum::<u64>(),
            "eligible": pass.eligible,
            "eligible_bytes": pass.eligible_bytes,
            "skipped": pass.skipped,
            "skipped_examples": pass.skipped_examples,
            "warnings": pass.warnings,
        }));
        return exit_status::SUCCESS;
    }
    println!("archived ({}):", archived.len());
    for row in &archived {
        println!(
            "  {} -> {} ({} -> {})",
            row.original_path.display(),
            row.archive_path.display(),
            human_bytes(row.bytes_in),
            human_bytes(row.bytes_out)
        );
    }
    if !config.archive {
        println!("archiving is disabled; nothing else is listed (aethyme transcripts enable)");
        return exit_status::SUCCESS;
    }
    print_pass(&pass);
    exit_status::SUCCESS
}
