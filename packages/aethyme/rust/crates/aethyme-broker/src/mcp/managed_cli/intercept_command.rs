use super::*;

// ---------------------------------------------------------------------------
// intercept

pub fn run_intercept(args: &[String]) -> u8 {
    let json = json_requested(args);
    match args.split_first() {
        Some((sub, rest)) if sub == "install" => intercept_install(rest),
        Some((sub, rest)) if sub == "uninstall" => intercept_uninstall(rest),
        Some((sub, rest)) if sub == "status" => intercept_status(rest),
        _ => report_error(
            json,
            "usage",
            "use `aethyme mcp intercept install|uninstall|status`",
            exit_status::USAGE,
        ),
    }
}

pub(super) fn intercept_install(args: &[String]) -> u8 {
    let parsed = match parse(args, &[], &["--dir"], 0) {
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
    let target = match intercept::aethyme_target() {
        Ok(target) => target,
        Err(message) => {
            return report_error(
                parsed.json,
                "aethyme_not_found",
                &message,
                exit_status::ENVIRONMENT,
            );
        }
    };
    let dir = parsed.one("--dir").map(PathBuf::from);
    let report = match intercept::install(&host, dir.as_deref(), &set, &target) {
        Ok(report) => report,
        Err(message) => {
            return report_error(
                parsed.json,
                "install_refused",
                &message,
                exit_status::REFUSED,
            );
        }
    };
    let status = intercept::status(&host, &set, std::env::var_os("PATH").as_deref());
    if parsed.json {
        print_json(&json!({
            "schema": INTERCEPT_SCHEMA,
            "action": "install",
            "report": report,
            "status": status,
        }));
        return exit_status::SUCCESS;
    }
    println!(
        "Installed {} shims in {} -> {}",
        report.shims.len(),
        report.shim_dir.display(),
        report.target.display()
    );
    println!("  managed entries: {}", report.managed_entries);
    println!("Add this line where agent hosts get their environment, so the shims come first:");
    println!("  {}", report.path_line);
    println!(
        "Aethyme never edits a shell profile. Only hosts started with this directory first in \
         PATH are intercepted."
    );
    if status.ahead_of_real_tools {
        println!("This shell already has it first in PATH.");
    }
    exit_status::SUCCESS
}
