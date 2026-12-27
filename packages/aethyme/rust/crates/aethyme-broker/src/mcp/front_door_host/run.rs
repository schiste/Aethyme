use super::*;

pub fn run(args: &[String]) -> u8 {
    let json = json_requested(args);
    let Some((command, rest)) = args.split_first() else {
        return report_error(
            json,
            "usage",
            "use `aethyme mcp front-door start|status|stop|serve|token`",
            exit_status::USAGE,
        );
    };
    let Some(directory) = mcp_directory() else {
        return report_error(
            json,
            "no_host_state",
            "the host state directory cannot be resolved",
            exit_status::ENVIRONMENT,
        );
    };
    let _span = crate::phase_telemetry::span("mcp_front_door_command");
    match command.as_str() {
        "token" => run_token(rest, &directory),
        "serve" | "start" | "status" | "stop" => match parse_options(rest) {
            Ok((port, json)) => match command.as_str() {
                "serve" => run_serve(&directory, port),
                "start" => run_start(&directory, port, json),
                "status" => run_status(&directory, port, json),
                _ => run_stop(&directory, port, json),
            },
            Err(message) => report_error(json, "usage", &message, exit_status::USAGE),
        },
        other => report_error(
            json,
            "usage",
            &format!("unknown front-door command {other:?}"),
            exit_status::USAGE,
        ),
    }
}

pub(super) fn run_token(args: &[String], directory: &Path) -> u8 {
    let json = json_requested(args);
    let store = TokenStore::new(directory);
    match args.first().map(String::as_str) {
        Some("path") => {
            if json {
                println!(
                    "{}",
                    json!({"schema": "aethyme.mcp-front-door-token/v1", "path": store.path()})
                );
            } else {
                println!("{}", store.path().display());
            }
            exit_status::SUCCESS
        }
        Some("rotate") => {
            let _span = crate::phase_telemetry::span("mcp_front_door_token_rotate");
            match store.rotate() {
                Ok(_) => {
                    if json {
                        println!(
                            "{}",
                            json!({"schema": "aethyme.mcp-front-door-token/v1", "rotated": true, "path": store.path()})
                        );
                    } else {
                        println!(
                            "aethyme mcp front-door: rotated the token in {}. A running front door \
                             uses it at once; give clients the new value: `export {TOKEN_ENV}=$(cat \
                             {})` for env-based entries, `aethyme mcp repair --front-door --apply` \
                             (with --literal-token) for entries that carry it.",
                            store.path().display(),
                            store.path().display()
                        );
                    }
                    exit_status::SUCCESS
                }
                Err(error) => report_error(
                    json,
                    "token_write_failed",
                    &format!("could not write the token: {error}"),
                    exit_status::ENVIRONMENT,
                ),
            }
        }
        _ => report_error(
            json,
            "usage",
            "use `token path` or `token rotate`",
            exit_status::USAGE,
        ),
    }
}
