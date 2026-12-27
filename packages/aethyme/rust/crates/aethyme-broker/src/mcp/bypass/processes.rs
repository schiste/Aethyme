use super::*;

/// The marker in a NUL-separated environment block.
pub fn marker_in(environment: &[u8]) -> Option<Marker> {
    let connect = format!("{CONNECT_MARKER}=");
    let fallback = format!("{FALLBACK_MARKER}=");
    let mut found = None;
    for variable in environment.split(|byte| *byte == 0) {
        if variable.starts_with(connect.as_bytes()) {
            return Some(Marker::Connect);
        }
        if variable.starts_with(fallback.as_bytes()) {
            found = Some(Marker::Fallback);
        }
    }
    found
}

/// `ps` rows of `pid ppid command`, the command split on spaces.
pub fn parse_ps(text: &str) -> Vec<Process> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let pid = words.next()?.parse().ok()?;
            let ppid = words.next()?.parse().ok()?;
            let argv: Vec<String> = words.map(str::to_string).collect();
            (!argv.is_empty()).then_some(Process {
                pid,
                ppid,
                argv,
                marker: None,
                readable: true,
            })
        })
        .collect()
}

pub(super) fn is_aethyme_starter(argv: &[String]) -> bool {
    let program = argv
        .first()
        .map(|program| program.rsplit('/').next().unwrap_or(program));
    program.is_some_and(|name| name.starts_with("aethyme"))
        && argv.get(1).map(String::as_str) == Some("mcp")
        && matches!(argv.get(2).map(String::as_str), Some("connect" | "hub"))
}
