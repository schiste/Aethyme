//! Who listens on a loopback port: an HTTP MCP server counts as ready only
//! when every TCP listener on its port belongs to its own process group and
//! is bound to `127.0.0.1`. "Something accepts connections" is never
//! enough: another local process could have taken the port first and would
//! then receive the agents' traffic.
//!
//! - Linux: `/proc/net/tcp` and `/proc/net/tcp6` list the listeners and
//!   their socket inodes; `/proc/<pid>/fd` of the group's processes tells
//!   which inodes are the group's.
//! - macOS: two counts that must agree. `netstat -an -p tcp` (C locale, 2 s
//!   deadline) lists every user's TCP sockets; only its leading columns
//!   (protocol, queues, local and foreign address, state), which come
//!   before anything a process controls, are read, to count the listeners
//!   on the port and their addresses. `lsof -a -g <group> -nP
//!   -iTCP:<port> -sTCP:LISTEN -Fdn`, limited to the server's own process
//!   group, gives the listening sockets the group owns (deduplicated by
//!   socket, since forked workers share one). Ours only when both counts
//!   are equal and every listener is on 127.0.0.1; fewer owned than
//!   listening is `listener_not_ours`; more owned than listening is
//!   inconsistent (`lsof` runs after `netstat`, so a listener bound between
//!   the two shows only in the second); anything unreadable or of an
//!   unexpected shape, an empty `netstat` table included, is unverifiable.
//!   No pid or process name is ever read from another user's socket entry,
//!   so a crafted process name cannot claim a listener. A process name
//!   with a line break could add a fake `LISTEN` line, which only raises
//!   the count: it fails closed.
//!   The host-wide count comes from the `net.inet.tcp.pcblist_n` sysctl
//!   (what `netstat` itself reads) when the kernel shows this user the
//!   table. macOS 27 returns only the table header to an unprivileged
//!   caller (and `netstat` prints nothing), so then the order is: `netstat`
//!   when it lists anything, else `lsof -nP -iTCP:<port> -sTCP:LISTEN` over
//!   every process this user can see. That last view cannot show another
//!   user's listener, which is safe here: the server's own listener must
//!   exist on `127.0.0.1:<port>` for the verdict to be `Ours`, and another
//!   user's listener on that exact address would have stopped it binding
//!   (a wildcard listener of theirs loses to the more specific loopback
//!   one for traffic to `127.0.0.1`).
//! - Anywhere else, or when the tool is missing or too slow: unverifiable,
//!   and the server is not used.

/// The verdict on one port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listeners {
    /// Every listener is the group's, on `127.0.0.1`.
    Ours,
    /// Nobody listens yet.
    None,
    /// A listener on this port belongs to another process.
    NotOurs,
    /// The group listens on something other than `127.0.0.1`.
    NotLoopback,
    /// Ownership could not be determined here.
    Unverifiable(String),
    /// The two snapshots disagree the way a listener bound between them
    /// would explain: the group's own listing, taken second, shows more
    /// listeners than the host-wide one. Reported exactly like
    /// `Unverifiable`; a caller still waiting for the server may look again
    /// (see [`Listeners::transient`]), and never treats it as ours.
    Inconsistent(String),
}

impl Listeners {
    /// The reason recorded when the server cannot be used.
    pub fn reason(&self) -> Option<String> {
        match self {
            Self::Ours | Self::None => None,
            Self::NotOurs => Some("listener_not_ours".into()),
            Self::NotLoopback => Some("not_loopback".into()),
            Self::Unverifiable(why) | Self::Inconsistent(why) => {
                Some(format!("listener_unverifiable:{why}"))
            }
        }
    }

    /// Ownership is unknown: nothing is proven wrong with the server.
    pub fn unproven(&self) -> bool {
        matches!(self, Self::Unverifiable(_) | Self::Inconsistent(_))
    }

    /// Unknown only because the two snapshots raced: looking again shortly
    /// may give a verdict. An `Unverifiable` listing (an empty `netstat`
    /// table, a missing or failing tool) stays so, and is never transient.
    pub fn transient(&self) -> bool {
        matches!(self, Self::Inconsistent(_))
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// One listener: whether it is bound to IPv4 loopback and whether the group
/// owns it.
struct Listener {
    loopback: bool,
    ours: bool,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn judge(listeners: &[Listener]) -> Listeners {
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

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashSet;
    use std::fs;

    use super::{Listener, Listeners, judge, parse_proc_net};

    /// 127.0.0.1 as `/proc/net/tcp` prints it (host byte order, little endian).
    const LOOPBACK_V4: &str = "0100007F";

    /// Socket inodes held open by the processes of `group`.
    fn group_sockets(group: u32) -> HashSet<u64> {
        let mut sockets = HashSet::new();
        let Ok(processes) = fs::read_dir("/proc") else {
            return sockets;
        };
        for process in processes.flatten() {
            let name = process.file_name();
            let Some(pid) = name
                .to_str()
                .filter(|name| name.bytes().all(|b| b.is_ascii_digit()))
            else {
                continue;
            };
            let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
                continue;
            };
            // After the `(comm)` field: state, ppid, pgrp.
            let pgrp = stat
                .rsplit_once(')')
                .and_then(|(_, rest)| rest.split_whitespace().nth(2))
                .and_then(|field| field.parse::<u32>().ok());
            if pgrp != Some(group) {
                continue;
            }
            let Ok(descriptors) = fs::read_dir(format!("/proc/{pid}/fd")) else {
                continue;
            };
            for descriptor in descriptors.flatten() {
                let Ok(target) = fs::read_link(descriptor.path()) else {
                    continue;
                };
                if let Some(inode) = target
                    .to_str()
                    .and_then(|target| target.strip_prefix("socket:["))
                    .and_then(|rest| rest.strip_suffix(']'))
                    .and_then(|inode| inode.parse().ok())
                {
                    sockets.insert(inode);
                }
            }
        }
        sockets
    }

    pub(super) fn check(port: u16, group: u32) -> Listeners {
        let Ok(v4) = fs::read_to_string("/proc/net/tcp") else {
            return Listeners::Unverifiable("proc_net_unreadable".into());
        };
        // No IPv6 table means no IPv6 listeners.
        let v6 = fs::read_to_string("/proc/net/tcp6").unwrap_or_default();
        let found: Vec<(bool, u64)> = parse_proc_net(&v4, port)
            .into_iter()
            .map(|(address, inode)| (address == LOOPBACK_V4, inode))
            .chain(
                parse_proc_net(&v6, port)
                    .into_iter()
                    .map(|(_, inode)| (false, inode)),
            )
            .collect();
        if found.is_empty() {
            return Listeners::None;
        }
        let ours = group_sockets(group);
        let listeners: Vec<Listener> = found
            .into_iter()
            .map(|(loopback, inode)| Listener {
                loopback,
                ours: ours.contains(&inode),
            })
            .collect();
        judge(&listeners)
    }
}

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

/// What `net.inet.tcp.pcblist_n` showed.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PcbList {
    /// Only the table header and trailer: the kernel hides the sockets from
    /// this caller (an unprivileged one on macOS 27), or there are none.
    Empty,
    /// Whether each TCP listener on the port is bound to 127.0.0.1 over IPv4.
    Listeners(Vec<bool>),
}

/// Bytes of the `xinpgen` header and trailer of a `pcblist_n` table.
const XINPGEN_LEN: usize = 24;
/// `xi_kind` of the `xinpcb_n` (addresses, ports) and `xtcpcb_n` (state)
/// records that describe one TCP socket.
const XSO_INPCB: u32 = 0x10;
const XSO_TCPCB: u32 = 0x20;
/// Offsets inside those records (XNU `in_pcb.h` and `tcp_var.h`).
const INPCB_LPORT: usize = 18;
const INPCB_VFLAG: usize = 48;
const INPCB_LOCAL_V4: usize = 80;
const TCPCB_STATE: usize = 36;
const INPCB_MIN: usize = INPCB_LOCAL_V4 + 4;
const TCPCB_MIN: usize = TCPCB_STATE + 4;
/// `inp_vflag` bit for an IPv4 socket and `t_state` of a listening socket.
const INP_IPV4: u8 = 1;
const TCPS_LISTEN: i32 = 1;

/// Read the TCP listeners on `port` from a `pcblist_n` table: the
/// `xinpgen` header, then per socket a series of records that each start
/// with `(length, kind)`, then the trailer. `None` when the table is
/// malformed, so the count is never a guess.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn parse_pcblist_n(table: &[u8], port: u16) -> Option<PcbList> {
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_ne_bytes(table.get(at..at + 4)?.try_into().ok()?))
    };
    if word(0)? as usize != XINPGEN_LEN {
        return None;
    }
    let mut at = XINPGEN_LEN;
    let mut sockets = 0_usize;
    let mut found = Vec::new();
    // Port match and loopback-ness of the socket whose state record is next.
    let mut pending: Option<(bool, bool)> = None;
    while at + XINPGEN_LEN < table.len() {
        let length = word(at)? as usize;
        let kind = word(at + 4)?;
        if length < 8 {
            return None;
        }
        let record = table.get(at..at.checked_add(length)?)?;
        if kind == XSO_INPCB {
            if record.len() < INPCB_MIN {
                return None;
            }
            let local_port = u16::from_be_bytes([record[INPCB_LPORT], record[INPCB_LPORT + 1]]);
            let loopback = record[INPCB_VFLAG] & INP_IPV4 != 0
                && record[INPCB_LOCAL_V4..INPCB_LOCAL_V4 + 4] == [127, 0, 0, 1];
            sockets += 1;
            pending = Some((local_port == port, loopback));
        } else if kind == XSO_TCPCB {
            if record.len() < TCPCB_MIN {
                return None;
            }
            let state = i32::from_ne_bytes(record[TCPCB_STATE..TCPCB_STATE + 4].try_into().ok()?);
            if let Some((on_port, loopback)) = pending.take()
                && on_port
                && state == TCPS_LISTEN
            {
                found.push(loopback);
            }
        }
        at += length;
    }
    if at + XINPGEN_LEN != table.len() || word(at)? as usize != XINPGEN_LEN {
        return None;
    }
    Some(if sockets == 0 {
        PcbList::Empty
    } else {
        PcbList::Listeners(found)
    })
}

/// Why a listing is unverifiable when it shows nothing the group holds, or
/// nothing at all.
pub const LISTING_EMPTY: &str = "listener_listing_empty";
/// Why a listing is inconsistent when the group holds more listeners than
/// the host-wide listing shows on the port, and at least one shows there.
pub const COUNT_MISMATCH: &str = "listener_count_mismatch";

/// Combine the host-wide listeners on the port with the ones the group owns.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn reconcile(all: &[bool], owned: &[bool]) -> Listeners {
    if all.is_empty() && !owned.is_empty() {
        // The group holds a listener the host-wide listing, taken just
        // before, does not show: bound between the two snapshots, or hidden
        // from that listing.
        Listeners::Inconsistent(LISTING_EMPTY.into())
    } else if all.is_empty() {
        Listeners::None
    } else if owned.len() < all.len() {
        Listeners::NotOurs
    } else if owned.len() > all.len() {
        // The same race with another listener already shown.
        Listeners::Inconsistent(COUNT_MISMATCH.into())
    } else if all.iter().chain(owned).any(|loopback| !loopback) {
        Listeners::NotLoopback
    } else {
        Listeners::Ours
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::{
        Listeners, PcbList, lsof_owned_sockets, netstat_listeners, parse_pcblist_n, reconcile,
    };

    const NETSTAT: &str = "/usr/sbin/netstat";
    const LSOF: &str = "/usr/sbin/lsof";
    const TOOL_TIMEOUT: Duration = Duration::from_secs(2);

    /// Run a tool under the C locale within [`TOOL_TIMEOUT`], reading its
    /// output while it runs; its exit status and output.
    fn run(program: &str, args: &[&str]) -> Result<(Option<i32>, String), String> {
        let mut child = Command::new(program)
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| format!("{program}_missing"))?;
        let Some(mut stdout) = child.stdout.take() else {
            let _killed = child.kill();
            let _reaped = child.wait();
            return Err("tool_output".into());
        };
        let reader = thread::spawn(move || {
            let mut text = String::new();
            stdout.read_to_string(&mut text).map(|_| text)
        });
        let deadline = Instant::now() + TOOL_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                _ => {
                    let _killed = child.kill();
                    let _reaped = child.wait();
                    let _drained = reader.join();
                    return Err("tool_timeout".into());
                }
            }
        };
        match reader.join() {
            Ok(Ok(text)) => Ok((status.code(), text)),
            _ => Err("tool_output".into()),
        }
    }

    /// The `net.inet.tcp.pcblist_n` table, grown until it fits.
    fn read_pcblist() -> Result<Vec<u8>, String> {
        let name = c"net.inet.tcp.pcblist_n";
        let mut size: libc::size_t = 0;
        // SAFETY: a null buffer asks only for the size; `size` is valid.
        let asked = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                std::ptr::null_mut(),
                &raw mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if asked != 0 {
            return Err("pcblist_unreadable".into());
        }
        for _ in 0..4 {
            // The table can grow between the two calls.
            let mut table = vec![0_u8; size + size / 4 + 4096];
            let mut length: libc::size_t = table.len();
            // SAFETY: `table` is writable for `length` bytes.
            let read = unsafe {
                libc::sysctlbyname(
                    name.as_ptr(),
                    table.as_mut_ptr().cast(),
                    &raw mut length,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if read == 0 {
                table.truncate(length);
                return Ok(table);
            }
            size = size.saturating_mul(2).max(65_536);
        }
        Err("pcblist_unreadable".into())
    }

    /// Listeners on the port in `lsof -nP -iTCP:<port> -sTCP:LISTEN -Fdn`
    /// over every process this user can see.
    fn user_visible(port: u16) -> Result<Vec<bool>, String> {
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
    fn host_listeners(port: u16) -> Result<Vec<bool>, String> {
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

    pub(super) fn check(port: u16, group: u32) -> Listeners {
        let all = match host_listeners(port) {
            Ok(all) => all,
            Err(reason) => return Listeners::Unverifiable(reason),
        };
        let selector = format!("-iTCP:{port}");
        let group_text = group.to_string();
        let owned = match run(
            LSOF,
            &[
                "-a",
                "-g",
                &group_text,
                "-nP",
                &selector,
                "-sTCP:LISTEN",
                "-Fdn",
            ],
        ) {
            // lsof exits 1 when it selects nothing.
            Ok((Some(0 | 1), text)) => match lsof_owned_sockets(&text, port) {
                Some(owned) => owned,
                None => return Listeners::Unverifiable("lsof_format".into()),
            },
            Ok(_) => return Listeners::Unverifiable("lsof_failed".into()),
            Err(reason) => return Listeners::Unverifiable(reason),
        };
        reconcile(&all, &owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_net_rows_are_read_by_port_and_state() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:B8AC 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0000000000000000 100 0 0 10 0
   1: 00000000:B8AC 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4343 1 0000000000000000 100 0 0 10 0
   2: 0100007F:B8AC 0100007F:9C40 01 00000000:00000000 00:00000000 00000000  1000        0 4444 1 0000000000000000 20 4 30 10 -1
   3: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4545 1 0000000000000000 100 0 0 10 0
";
        assert_eq!(
            parse_proc_net(table, 0xB8AC),
            vec![
                ("0100007F".to_string(), 4242),
                ("00000000".to_string(), 4343)
            ]
        );
    }

    #[test]
    fn a_verdict_needs_every_listener_ours_and_on_loopback() {
        let listener = |loopback, ours| Listener { loopback, ours };
        assert_eq!(judge(&[]), Listeners::None);
        assert_eq!(judge(&[listener(true, true)]), Listeners::Ours);
        assert_eq!(
            judge(&[listener(true, true), listener(true, false)]),
            Listeners::NotOurs
        );
        assert_eq!(
            judge(&[listener(true, true), listener(false, true)]),
            Listeners::NotLoopback
        );
        assert_eq!(
            Listeners::NotOurs.reason().as_deref(),
            Some("listener_not_ours")
        );
    }

    #[test]
    fn netstat_counts_listeners_from_the_leading_columns_only() {
        let table = "Active Internet connections (including servers)
Proto Recv-Q Send-Q  Local Address          Foreign Address        (state)      rhiwat  shiwat    pid   epid
tcp4       0      0  127.0.0.1.47300        *.*                    LISTEN       131072  131072   4242      0
tcp46      0      0  *.47300                *.*                    LISTEN       131072  131072   4343      0
tcp4       0      0  127.0.0.1.47300        127.0.0.1.50000        ESTABLISHED  408241  146988   4242      0
tcp4       0      0  127.0.0.1.147300       *.*                    LISTEN       131072  131072   4444      0
udp4       0      0  *.47300                *.*                                 786896    9216   4545      0
";
        assert_eq!(netstat_listeners(table, 47300), Some(vec![true, false]));
        assert_eq!(netstat_listeners(table, 47301), Some(Vec::new()));
        // Hostile trailing columns (a process name with spaces, colons and
        // a `name:1234` shape) change nothing: only the leading columns count.
        let hostile = "tcp4       0      0  127.0.0.1.47300        *.*                    LISTEN       0 0 131072 131072   evil name:1234 x:99 more:5150  00102
tcp6       0      0  ::1.47300              *.*                    LISTEN       0 0 131072 131072   a b c:4242
";
        assert_eq!(netstat_listeners(hostile, 47300), Some(vec![true, false]));
        // A line of an unexpected shape makes the count unknown.
        let truncated = "tcp4       0      0  127.0.0.1.47300\n";
        assert_eq!(netstat_listeners(truncated, 47300), None);
        let not_counters = "tcp4  x  0  127.0.0.1.47300  *.*  LISTEN\n";
        assert_eq!(netstat_listeners(not_counters, 47300), None);
        let odd_protocol = "tcpX  0  0  127.0.0.1.47300  *.*  LISTEN\n";
        assert_eq!(netstat_listeners(odd_protocol, 47300), None);
        assert_eq!(netstat_listeners("", 47300), Some(Vec::new()));
    }

    #[test]
    fn lsof_sockets_are_deduplicated_and_need_their_address() {
        // Two workers of the group share one listening socket.
        let shared =
            "p4242\nf5\nd0x1a2b3c\nn127.0.0.1:47300\np4243\nf5\nd0x1a2b3c\nn127.0.0.1:47300\n";
        assert_eq!(lsof_owned_sockets(shared, 47300), Some(vec![true]));
        let two = "p4242\nf5\nd0x1\nn127.0.0.1:47300\nf6\nd0x2\nn*:47300\n";
        assert_eq!(lsof_owned_sockets(two, 47300), Some(vec![true, false]));
        assert_eq!(lsof_owned_sockets("", 47300), Some(Vec::new()));
        let no_address = "p4242\nf5\nn127.0.0.1:47300\n";
        assert_eq!(lsof_owned_sockets(no_address, 47300), None);
    }

    #[test]
    fn listeners_are_ours_only_when_the_counts_agree() {
        assert_eq!(reconcile(&[], &[]), Listeners::None);
        assert_eq!(
            reconcile(&[], &[true]),
            Listeners::Inconsistent(LISTING_EMPTY.into())
        );
        assert_eq!(reconcile(&[true], &[true]), Listeners::Ours);
        assert_eq!(reconcile(&[true, true], &[true]), Listeners::NotOurs);
        assert_eq!(reconcile(&[true], &[]), Listeners::NotOurs);
        assert_eq!(
            reconcile(&[true], &[true, true]),
            Listeners::Inconsistent(COUNT_MISMATCH.into())
        );
        assert_eq!(reconcile(&[false], &[false]), Listeners::NotLoopback);
    }

    #[test]
    fn only_a_snapshot_race_is_transient_and_both_report_as_unverifiable() {
        let race = reconcile(&[], &[true]);
        assert!(race.transient() && race.unproven());
        assert!(reconcile(&[true], &[true, true]).transient());
        // The empty-table refusal and every other unknown are not retried.
        let empty_table = Listeners::Unverifiable(LISTING_EMPTY.into());
        assert!(!empty_table.transient() && empty_table.unproven());
        for settled in [
            Listeners::Ours,
            Listeners::None,
            Listeners::NotOurs,
            Listeners::NotLoopback,
        ] {
            assert!(!settled.transient() && !settled.unproven());
        }
        // Consumers see the same reason string for either.
        assert_eq!(race.reason(), empty_table.reason());
        assert_eq!(
            race.reason().as_deref(),
            Some("listener_unverifiable:listener_listing_empty")
        );
    }

    /// A `pcblist_n` table built from the XNU record layout: one
    /// `(local port, IPv4 local address, state)` socket per entry. The
    /// kernel returns nothing to an unprivileged caller on the macOS this
    /// was written on, so no real table could be captured.
    fn pcblist(sockets: &[(u16, [u8; 4], i32)]) -> Vec<u8> {
        let header = |count: u32| {
            let mut gen_header = Vec::new();
            for word in [24_u32, count] {
                gen_header.extend(word.to_ne_bytes());
            }
            gen_header.resize(24, 0);
            gen_header
        };
        let mut table = header(sockets.len() as u32);
        for (port, address, state) in sockets {
            let mut socket = vec![0_u8; 8 + 8];
            socket[0..4].copy_from_slice(&16_u32.to_ne_bytes());
            socket[4..8].copy_from_slice(&1_u32.to_ne_bytes());
            table.extend(socket);
            let mut inpcb = vec![0_u8; 128];
            inpcb[0..4].copy_from_slice(&128_u32.to_ne_bytes());
            inpcb[4..8].copy_from_slice(&XSO_INPCB.to_ne_bytes());
            inpcb[INPCB_LPORT..INPCB_LPORT + 2].copy_from_slice(&port.to_be_bytes());
            inpcb[INPCB_VFLAG] = INP_IPV4;
            inpcb[INPCB_LOCAL_V4..INPCB_LOCAL_V4 + 4].copy_from_slice(address);
            table.extend(inpcb);
            let mut tcpcb = vec![0_u8; 64];
            tcpcb[0..4].copy_from_slice(&64_u32.to_ne_bytes());
            tcpcb[4..8].copy_from_slice(&XSO_TCPCB.to_ne_bytes());
            tcpcb[TCPCB_STATE..TCPCB_STATE + 4].copy_from_slice(&state.to_ne_bytes());
            table.extend(tcpcb);
        }
        table.extend(header(sockets.len() as u32));
        table
    }

    #[test]
    fn pcblist_listeners_are_read_by_port_state_and_address() {
        let table = pcblist(&[
            (47300, [127, 0, 0, 1], TCPS_LISTEN),
            (47300, [0, 0, 0, 0], TCPS_LISTEN),
            // Established, and another port: neither counts.
            (47300, [127, 0, 0, 1], 4),
            (47301, [127, 0, 0, 1], TCPS_LISTEN),
        ]);
        assert_eq!(
            parse_pcblist_n(&table, 47300),
            Some(PcbList::Listeners(vec![true, false]))
        );
        assert_eq!(
            parse_pcblist_n(&table, 40000),
            Some(PcbList::Listeners(Vec::new()))
        );
    }

    #[test]
    fn a_header_only_pcblist_is_hidden_and_a_damaged_one_is_unknown() {
        // What macOS 27 returns to an unprivileged caller.
        assert_eq!(parse_pcblist_n(&pcblist(&[]), 47300), Some(PcbList::Empty));
        let table = pcblist(&[(47300, [127, 0, 0, 1], TCPS_LISTEN)]);
        assert_eq!(parse_pcblist_n(&table[..table.len() - 5], 47300), None);
        assert_eq!(parse_pcblist_n(&[], 47300), None);
        let mut wrong_header = table.clone();
        wrong_header[0] = 7;
        assert_eq!(parse_pcblist_n(&wrong_header, 47300), None);
        let mut zero_length = table;
        zero_length[24..28].copy_from_slice(&0_u32.to_ne_bytes());
        assert_eq!(parse_pcblist_n(&zero_length, 47300), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_real_loopback_listener_is_detected_on_this_host() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // SAFETY: getpgrp takes no arguments.
        let own = u32::try_from(unsafe { libc::getpgrp() }).unwrap();
        assert_eq!(check(port, own), Listeners::Ours);
        assert_eq!(check(port, own.wrapping_add(1_000_000)), Listeners::NotOurs);
        drop(listener);
        assert_eq!(check(port, own), Listeners::None);
        let wide = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let wide_port = wide.local_addr().unwrap().port();
        assert_eq!(check(wide_port, own), Listeners::NotLoopback);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_listener_of_another_group_is_not_ours() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // SAFETY: getpgrp takes no arguments.
        let own = u32::try_from(unsafe { libc::getpgrp() }).unwrap();
        assert_eq!(check(port, own), Listeners::Ours);
        assert_eq!(check(port, own.wrapping_add(1_000_000)), Listeners::NotOurs);
        drop(listener);
        assert_eq!(check(port, own), Listeners::None);
        let wide = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let wide_port = wide.local_addr().unwrap().port();
        assert_eq!(check(wide_port, own), Listeners::NotLoopback);
    }
}
