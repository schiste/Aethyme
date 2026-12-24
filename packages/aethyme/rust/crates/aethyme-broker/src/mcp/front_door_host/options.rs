use super::*;

// ---------------------------------------------------------------------------
// Commands

pub(super) fn json_requested(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--json")
}

pub(super) fn report_error(json: bool, code: &str, message: &str, exit: u8) -> u8 {
    if json {
        println!(
            "{}",
            json!({"schema": super::super::cli::ERROR_SCHEMA, "code": code, "message": message})
        );
    } else {
        eprintln!("aethyme mcp front-door: {message}");
    }
    exit
}

/// `--port <n>` and `--json`; anything else is a usage error.
pub(super) fn parse_options(args: &[String]) -> Result<(Option<u16>, bool), String> {
    let mut port = None;
    let mut json = false;
    let mut iterator = args.iter();
    while let Some(arg) = iterator.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--port" => {
                let value = iterator.next().ok_or("--port takes a number")?;
                port = Some(
                    value
                        .parse::<u16>()
                        .ok()
                        .filter(|port| *port != 0)
                        .ok_or("--port takes a number from 1 to 65535")?,
                );
            }
            other => return Err(format!("unexpected argument {other:?}")),
        }
    }
    Ok((port, json))
}

pub(super) fn mcp_directory() -> Option<PathBuf> {
    super::super::host_directory()
}
