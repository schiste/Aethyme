use super::*;

pub(super) fn intercept_uninstall(args: &[String]) -> u8 {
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
    let report = match intercept::uninstall(&host) {
        Ok(report) => report,
        Err(message) => {
            return report_error(
                parsed.json,
                "uninstall_failed",
                &message,
                exit_status::FAILED,
            );
        }
    };
    if parsed.json {
        print_json(&json!({"schema": INTERCEPT_SCHEMA, "action": "uninstall", "report": report}));
        return exit_status::SUCCESS;
    }
    println!(
        "Removed {} shims{}{}.",
        report.removed.len(),
        if report.directory_removed {
            " and the shim directory"
        } else {
            ""
        },
        if report.match_file_removed {
            " and the match file"
        } else {
            ""
        }
    );
    println!("Remove the PATH line you added for agent hosts, if any.");
    exit_status::SUCCESS
}

pub(super) fn intercept_status(args: &[String]) -> u8 {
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
    let status = intercept::status(&host, &set, std::env::var_os("PATH").as_deref());
    if parsed.json {
        print_json(&json!({"schema": INTERCEPT_SCHEMA, "action": "status", "status": status}));
        return exit_status::SUCCESS;
    }
    print_intercept_text(&status);
    exit_status::SUCCESS
}

pub(super) fn print_intercept_text(status: &intercept::InterceptStatus) {
    if !status.installed {
        println!("interception: not installed (`aethyme mcp intercept install`)");
        return;
    }
    println!(
        "interception: {} ({}), match file {}",
        if status.complete {
            "complete"
        } else {
            "incomplete"
        },
        status.shim_dir.display(),
        status.match_file_state
    );
    if !status.missing_shims.is_empty() {
        println!("  missing shims: {}", status.missing_shims.join(", "));
    }
    if !status.broken_shims.is_empty() {
        println!("  broken shims: {}", status.broken_shims.join(", "));
    }
    if status.ahead_of_real_tools {
        println!("  on PATH ahead of the real launchers in this shell");
    } else if status.on_path {
        println!("  on PATH but behind a real launcher in this shell");
    } else {
        println!("  not on this shell's PATH; add: {}", status.path_line);
    }
}
