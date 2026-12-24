use super::*;

/// For each TCP listener on `port` in `netstat -an -p tcp` output: whether
/// it is bound to 127.0.0.1 over IPv4. Only the leading columns are read
/// (`Proto Recv-Q Send-Q Local Foreign (state)`); `None` when any TCP line
/// does not have that shape, so the count is never a guess.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn netstat_listeners(text: &str, port: u16) -> Option<Vec<bool>> {
    let suffix = format!(".{port}");
    let loopback = format!("127.0.0.1{suffix}");
    let mut found = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(proto) = fields.next() else {
            continue;
        };
        if !proto.starts_with("tcp") {
            continue;
        }
        if !matches!(proto, "tcp4" | "tcp6" | "tcp46") {
            return None;
        }
        let (Some(receive), Some(send), Some(local), Some(_foreign), Some(state)) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return None;
        };
        let counter = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        if !counter(receive) || !counter(send) {
            return None;
        }
        if state == "LISTEN" && local.ends_with(&suffix) {
            found.push(proto == "tcp4" && local == loopback);
        }
    }
    Some(found)
}

/// The group's own listening sockets on `port` from `lsof -a -g <group> -nP
/// -iTCP:<port> -sTCP:LISTEN -Fdn` (fields `p`, `f`, `d`, `n`): whether each
/// distinct socket (by its `d` kernel address) is bound to 127.0.0.1.
/// `None` when a name comes without its socket address.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn lsof_owned_sockets(text: &str, port: u16) -> Option<Vec<bool>> {
    let loopback = format!("127.0.0.1:{port}");
    let mut sockets = std::collections::BTreeMap::new();
    let mut device: Option<&str> = None;
    for line in text.lines() {
        match line.split_at_checked(1) {
            Some(("p" | "f", _)) => device = None,
            Some(("d", value)) => device = Some(value),
            Some(("n", name)) => {
                let socket = device.take()?;
                sockets.insert(socket, name == loopback);
            }
            _ => {}
        }
    }
    Some(sockets.into_values().collect())
}
