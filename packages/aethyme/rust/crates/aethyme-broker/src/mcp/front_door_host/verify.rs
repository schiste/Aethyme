use super::*;

/// Whether `command` is an aethyme binary running `mcp front-door serve`.
///
/// `ps` prints the executable path unquoted, so a path with spaces (every
/// worktree under `Application Support`) is several words. The program is
/// everything before the `mcp front-door serve` words: one word, or a longer
/// text only when it names an existing file, so `python3 /x/aethyme mcp ...`
/// is still refused.
pub(in super::super) fn is_front_door_command(command: &str) -> bool {
    let Some(end) = command.find(" mcp front-door serve") else {
        return false;
    };
    // The words after the program must be exactly `mcp front-door serve`.
    let rest = &command[end + 1..];
    let mut after = rest.split_whitespace();
    if after.by_ref().take(3).collect::<Vec<_>>() != ["mcp", "front-door", "serve"] {
        return false;
    }
    let program = command[..end].trim();
    if program.contains(char::is_whitespace) && !Path::new(program).is_file() {
        return false;
    }
    Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("aethyme"))
}

/// Proves that what listens on `port` is this user's own front door: the
/// state file is private and ours, names this port and a pid above 1, that
/// process belongs to this user and runs `aethyme mcp front-door serve`, and
/// it owns every listener on the port (it starts in its own session, so its
/// pid is its process group). Only then may the token be sent to the port or
/// a signal sent to the pid. Returns the pid.
pub(in super::super) fn verify_front_door(
    directory: &Path,
    port: u16,
    facts: &dyn Fn(u32) -> Option<(u32, String)>,
    listeners: &dyn Fn(u16, u32) -> Listeners,
) -> Result<u32, String> {
    let _span = crate::phase_telemetry::span("mcp_front_door_verify");
    let state = read_state(directory)?;
    if state.port != port {
        return Err("state_names_another_port".into());
    }
    let (uid, command) = facts(state.pid).ok_or_else(|| "recorded_process_gone".to_string())?;
    // SAFETY: geteuid has no arguments and cannot fail.
    if uid != unsafe { libc::geteuid() } {
        return Err("recorded_process_not_ours".into());
    }
    if !is_front_door_command(&command) {
        return Err("recorded_process_not_a_front_door".into());
    }
    match listeners(port, state.pid) {
        Listeners::Ours => Ok(state.pid),
        other => Err(other.reason().unwrap_or_else(|| "listener_not_ours".into())),
    }
}

pub(super) fn verify_live(directory: &Path, port: u16) -> Result<u32, String> {
    verify_front_door(directory, port, &process_facts, &listen::check)
}

/// Whether anything accepts connections on the port (no data is sent).
pub(super) fn port_is_held(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(1),
    )
    .is_ok()
}
