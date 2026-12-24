use super::*;

// ---------------------------------------------------------------------------
// bypass

pub fn run_bypass(args: &[String]) -> u8 {
    let parsed = match parse(args, &[], &[], 0) {
        Ok(parsed) => parsed,
        Err(message) => {
            return report_error(json_requested(args), "usage", &message, exit_status::USAGE);
        }
    };
    let host = match host_or_error(parsed.json) {
        Ok(host) => host,
        Err(code) => return code,
    };
    let set = MatchSet::from_loaded(&load_host(&host));
    let report = bypass::scan(&set, Some(&host), bypass::BUDGET);
    bypass::record(&host, &report);
    if parsed.json {
        print_json(&json!({"schema": BYPASS_SCHEMA, "report": report}));
        return exit_status::SUCCESS;
    }
    print_bypass_text(&report, set.is_empty());
    exit_status::SUCCESS
}

pub(super) fn print_bypass_text(report: &bypass::BypassReport, no_managed: bool) {
    if no_managed {
        println!("bypass: no managed MCP servers are configured");
        return;
    }
    if report.state != "complete" {
        println!(
            "bypass: inconclusive ({})",
            report.reason.as_deref().unwrap_or("unknown")
        );
        return;
    }
    if report.total() == 0 {
        println!("bypass: none among {} processes", report.processes_scanned);
    }
    for entry in &report.entries {
        if entry.via_connect > 0 || entry.fallback > 0 {
            println!(
                "{}: {} via connect (descendants included), {} connect fallback{}",
                entry.name,
                entry.via_connect,
                entry.fallback,
                if entry.fallback == 1 { "" } else { "s" }
            );
        }
        if entry.processes == 0 {
            continue;
        }
        let matched: Vec<String> = entry
            .matched
            .iter()
            .map(|(name, count)| format!("{name} {count}"))
            .collect();
        println!(
            "bypass: {} has {} process{} not started through connect ({})",
            entry.name,
            entry.processes,
            if entry.processes == 1 { "" } else { "es" },
            matched.join(", ")
        );
    }
}
