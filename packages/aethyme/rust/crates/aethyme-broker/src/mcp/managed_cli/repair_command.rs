use super::*;

// ---------------------------------------------------------------------------
// repair

pub fn run_repair(args: &[String]) -> u8 {
    if args.iter().any(|arg| arg == "--front-door") {
        return super::super::front_door_wiring::run_command(args);
    }
    let started = Instant::now();
    let parsed = match parse(
        args,
        &["--check", "--apply", "--auto"],
        &["--agent", "--codex-config", "--claude-config"],
        0,
    ) {
        Ok(parsed) => parsed,
        Err(message) => {
            return report_error(json_requested(args), "usage", &message, exit_status::USAGE);
        }
    };
    if parsed.flag("--check") && parsed.flag("--apply") {
        return report_error(
            parsed.json,
            "usage",
            "use --check or --apply, not both",
            exit_status::USAGE,
        );
    }
    let agent = parsed.one("--agent");
    if agent
        .as_deref()
        .is_some_and(|agent| agent != "codex" && agent != "claude")
    {
        return report_error(
            parsed.json,
            "usage",
            "--agent takes codex or claude",
            exit_status::USAGE,
        );
    }
    let host = match host_or_error(parsed.json) {
        Ok(host) => host,
        Err(code) => return code,
    };
    let phase = Instant::now();
    let set = MatchSet::from_loaded(&load_host(&host));
    let config_ms = elapsed_ms(phase);
    let cwd = std::env::current_dir().ok();
    let locations = repair::Locations::discover(
        cwd.as_deref(),
        parsed.one("--codex-config").map(PathBuf::from),
        parsed.one("--claude-config").map(PathBuf::from),
    );
    let targets = locations.targets(agent.as_deref());
    let options = repair::Options {
        apply: parsed.flag("--apply"),
        auto: parsed.flag("--auto"),
        deadline: None,
        backup_dir: host.join(repair::BACKUP_DIRECTORY),
        aethyme: match intercept::aethyme_target() {
            Ok(path) => path,
            Err(message) => {
                return report_error(
                    parsed.json,
                    "aethyme_not_found",
                    &message,
                    exit_status::ENVIRONMENT,
                );
            }
        },
    };
    let report = repair::run(&set, &targets, &locations, &options);
    repair::record(&host, &report, elapsed_ms(started));
    let failed = report
        .files
        .iter()
        .any(|file| matches!(file.state, "contended" | "write_failed"));
    if parsed.json {
        print_json(&json!({
            "schema": REPAIR_SCHEMA,
            "report": report,
            "phases_ms": {"config_load": config_ms, "total": elapsed_ms(started)},
        }));
    } else if options.auto {
        // Meant for hooks: silent on a no-op, one line when it repaired.
        if report.repaired > 0 {
            println!(
                "aethyme mcp: repaired {} managed server entr{}; it takes effect at the next \
                 agent start",
                report.repaired,
                if report.repaired == 1 { "y" } else { "ies" }
            );
        }
    } else {
        print_repair_text(&report, set.is_empty());
    }
    if failed {
        exit_status::FAILED
    } else {
        exit_status::SUCCESS
    }
}

pub(super) fn print_repair_text(report: &repair::Report, no_managed: bool) {
    if no_managed {
        println!("No managed MCP servers are configured (`aethyme mcp manage add`).");
        return;
    }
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
        for finding in &file.findings {
            println!(
                "  {} [{}] -> {} (program {}, {} {}): {}{}",
                finding.server,
                finding.scope,
                finding.entry,
                finding.program,
                finding.matched_kind,
                finding.matched,
                finding.state,
                finding
                    .reason
                    .map(|reason| format!(" ({reason})"))
                    .unwrap_or_default()
            );
        }
        if file.already_managed > 0 {
            println!(
                "  {} entr{} already start through connect",
                file.already_managed,
                if file.already_managed == 1 {
                    "y"
                } else {
                    "ies"
                }
            );
        }
        if let Some(backup) = &file.backup {
            println!("  backup: {}", backup.display());
        }
    }
    if report.mode == "check"
        && report
            .files
            .iter()
            .flat_map(|file| &file.findings)
            .any(|finding| finding.state == "would_repair")
    {
        println!(
            "Run `aethyme mcp repair --apply` to rewrite them (takes effect at the next agent start)."
        );
    }
    let json_touched = report.files.iter().any(|file| {
        file.kind != repair::TargetKind::CodexToml
            && file
                .findings
                .iter()
                .any(|finding| matches!(finding.state, "would_repair" | "repaired"))
    });
    if json_touched {
        println!(
            "Run `aethyme mcp repair --apply` for the JSON configurations while no agent host is \
             running: a running host can save its in-memory copy over the change."
        );
    }
}
