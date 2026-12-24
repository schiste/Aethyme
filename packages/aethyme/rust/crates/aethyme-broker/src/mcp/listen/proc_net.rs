use super::*;

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// One listener: whether it is bound to IPv4 loopback and whether the group
/// owns it.
pub(super) struct Listener {
    pub(super) loopback: bool,
    pub(super) ours: bool,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn judge(listeners: &[Listener]) -> Listeners {
    if listeners.is_empty() {
        Listeners::None
    } else if listeners.iter().any(|listener| !listener.ours) {
        Listeners::NotOurs
    } else if listeners.iter().any(|listener| !listener.loopback) {
        Listeners::NotLoopback
    } else {
        Listeners::Ours
    }
}

/// Judge the TCP listeners on `port` against process group `group`.
pub fn check(port: u16, group: u32) -> Listeners {
    #[cfg(target_os = "linux")]
    {
        linux::check(port, group)
    }
    #[cfg(target_os = "macos")]
    {
        macos::check(port, group)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _unused = (port, group);
        Listeners::Unverifiable("unsupported_platform".into())
    }
}

/// `(local address hex, inode)` of each listening socket on `port` in one
/// `/proc/net/tcp*` table.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_proc_net(table: &str, port: u16) -> Vec<(String, u64)> {
    let wanted = format!("{port:04X}");
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let (address, local_port) = fields.get(1)?.rsplit_once(':')?;
            // 0A: TCP_LISTEN.
            (local_port.eq_ignore_ascii_case(&wanted) && *fields.get(3)? == "0A")
                .then(|| Some((address.to_ascii_uppercase(), fields.get(9)?.parse().ok()?)))
                .flatten()
        })
        .collect()
}
