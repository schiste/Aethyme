use super::*;

pub(super) fn print_state(json: bool, running: bool, outcome: &str, status: &Value) -> u8 {
    if json {
        println!(
            "{}",
            json!({"schema": "aethyme.mcp-front-door/v1", "running": running, "outcome": outcome, "status": status})
        );
    } else {
        println!(
            "front door: {outcome}; pid {}, 127.0.0.1:{}, {} session(s)",
            status.get("pid").and_then(Value::as_u64).unwrap_or(0),
            status.get("port").and_then(Value::as_u64).unwrap_or(0),
            status.get("sessions").and_then(Value::as_u64).unwrap_or(0)
        );
        if let Some(servers) = status.get("servers").and_then(Value::as_array) {
            for server in servers {
                println!(
                    "  {} [{}] upstream running: {}, upstream authenticated: {}",
                    server.get("name").and_then(Value::as_str).unwrap_or("?"),
                    server.get("kind").and_then(Value::as_str).unwrap_or("?"),
                    server
                        .get("upstream_running")
                        .map_or("n/a".into(), ToString::to_string),
                    server
                        .get("upstream_authenticated")
                        .map_or("n/a".into(), ToString::to_string),
                );
            }
        }
        if let Some(counters) = status.get("counters") {
            println!("  counters: {counters}");
        }
        if let Some(warnings) = status.get("warnings").and_then(Value::as_array) {
            for warning in warnings.iter().filter_map(Value::as_str) {
                println!("  WARNING: {warning}");
            }
        }
    }
    exit_status::SUCCESS
}

pub(super) fn run_status(directory: &Path, port: Option<u16>, json: bool) -> u8 {
    let store = TokenStore::new(directory);
    let port = port
        .or_else(|| recorded_port(directory))
        .unwrap_or(DEFAULT_PORT);
    let token = store.read();
    match token
        .ok()
        .and_then(|token| query_status(directory, port, &token).ok())
    {
        Some(status) => print_state(json, true, "running", &status),
        None => {
            if json {
                println!(
                    "{}",
                    json!({"schema": "aethyme.mcp-front-door/v1", "running": false, "port": port, "token_file": store.path()})
                );
            } else {
                println!(
                    "front door: not running on 127.0.0.1:{port} (start it with `aethyme mcp front-door start`)"
                );
            }
            exit_status::SUCCESS
        }
    }
}
