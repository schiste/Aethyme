use super::*;

pub(super) fn current_plan(directory: &Path) -> io::Result<Plan> {
    // SAFETY: getuid takes no arguments and cannot fail.
    let uid = unsafe { libc::getuid() };
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| invalid("HOME is not set"))?;
    let executable = std::env::current_exe()?.canonicalize()?;
    plan(
        &home,
        uid,
        &executable,
        directory,
        &super::super::hub_client::hub_environment(),
    )
}

#[cfg(target_os = "macos")]
pub(super) fn directory_for_cli() -> io::Result<PathBuf> {
    super::super::hub_client::hub_directory()
        .ok_or_else(|| invalid("the host state directory is unusable"))
}

/// `aethyme mcp hub service install|uninstall|status [--json]`.
pub fn run(args: &[String]) -> u8 {
    let json_output = args.iter().any(|arg| arg == "--json");
    let action = args.iter().find(|arg| !arg.starts_with("--"));
    #[cfg(target_os = "macos")]
    {
        use crate::exit_status;
        let run = &crate::scheduled_service::launchd::launchctl;
        let fail = |message: String| -> u8 {
            if json_output {
                println!("{}", json!({"schema": SCHEMA, "error": message}));
            } else {
                eprintln!("aethyme mcp hub service: {message}");
            }
            exit_status::ENVIRONMENT
        };
        let plan = match directory_for_cli().and_then(|directory| current_plan(&directory)) {
            Ok(plan) => plan,
            Err(error) => return fail(error.to_string()),
        };
        match action.map(String::as_str) {
            Some("install") => match install_with(&plan, run) {
                Ok(unchanged) => {
                    let note = if unchanged {
                        "already installed"
                    } else {
                        "installed"
                    };
                    if json_output {
                        println!(
                            "{}",
                            json!({"schema": SCHEMA, "label": LABEL, "result": note, "unit_path": plan.unit_path})
                        );
                    } else {
                        println!(
                            "mcp hub service: {note} ({}); the next shared `connect` starts the hub through launchd",
                            plan.unit_path.display()
                        );
                    }
                    exit_status::SUCCESS
                }
                Err(error) => fail(error.to_string()),
            },
            Some("uninstall") => match uninstall_with(&plan, run) {
                Ok(existed) => {
                    let note = if existed { "removed" } else { "not installed" };
                    if json_output {
                        println!(
                            "{}",
                            json!({"schema": SCHEMA, "label": LABEL, "result": note})
                        );
                    } else {
                        println!("mcp hub service: {note}");
                    }
                    exit_status::SUCCESS
                }
                Err(error) => fail(error.to_string()),
            },
            Some("status") => match status_with(&plan, run) {
                Ok(status) => {
                    let hub = super::super::hub_client::query_status();
                    if json_output {
                        println!("{}", status.to_json(hub.as_ref()));
                    } else {
                        let loaded = match status.loaded {
                            Some(true) => "loaded",
                            Some(false) => "not loaded",
                            None => "launchd did not answer",
                        };
                        println!(
                            "mcp hub service: {}, {}, {loaded}; hub {}",
                            if status.installed {
                                "installed"
                            } else {
                                "not installed"
                            },
                            if status.installed && !status.current {
                                "from another build or environment (connect ignores it; run install again)"
                            } else {
                                "current"
                            },
                            hub.as_ref()
                                .map_or("not running".to_string(), |hub| format!(
                                    "running (pid {})",
                                    hub.get("pid").and_then(Value::as_u64).unwrap_or(0)
                                )),
                        );
                    }
                    exit_status::SUCCESS
                }
                Err(error) => fail(error.to_string()),
            },
            _ => {
                eprintln!("aethyme mcp hub service: use install, uninstall or status [--json]");
                exit_status::USAGE
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _unused = (json_output, action);
        eprintln!("aethyme mcp hub service: launchd agents exist only on macOS");
        crate::exit_status::ENVIRONMENT
    }
}
