use super::*;

/// Listeners on the port in `lsof -nP -iTCP:<port> -sTCP:LISTEN -Fdn`
/// over every process this user can see.
pub(super) fn user_visible(port: u16) -> Result<Vec<bool>, String> {
    let _span = crate::phase_telemetry::span("mcp_listener_lsof_user_view");
    let selector = format!("-iTCP:{port}");
    match run(LSOF, &["-nP", &selector, "-sTCP:LISTEN", "-Fdn"]) {
        // lsof exits 1 when it selects nothing.
        Ok((Some(0 | 1), text)) => {
            lsof_owned_sockets(&text, port).ok_or_else(|| "lsof_format".to_string())
        }
        Ok(_) => Err("lsof_failed".into()),
        Err(reason) => Err(reason),
    }
}

/// Every TCP listener on the port that can be seen from here.
pub(super) fn host_listeners(port: u16) -> Result<Vec<bool>, String> {
    {
        let _span = crate::phase_telemetry::span("mcp_listener_pcblist_read");
        if let Ok(table) = read_pcblist()
            && let Some(PcbList::Listeners(all)) = parse_pcblist_n(&table, port)
        {
            return Ok(all);
        }
    }
    // The kernel hid the table (or it is unreadable): `netstat` when it
    // shows anything, else this user's own view.
    let _span = crate::phase_telemetry::span("mcp_listener_netstat_fallback");
    match run(NETSTAT, &["-an", "-p", "tcp"]) {
        Ok((Some(0), text)) if !text.trim().is_empty() => {
            netstat_listeners(&text, port).ok_or_else(|| "netstat_format".to_string())
        }
        _ => user_visible(port),
    }
}
