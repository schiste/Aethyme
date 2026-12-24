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

#[cfg(target_os = "linux")]
mod linux;

/// Why a listing is unverifiable when it shows nothing the group holds, or
/// nothing at all.
pub const LISTING_EMPTY: &str = "listener_listing_empty";

/// Why a listing is inconsistent when the group holds more listeners than
/// the host-wide listing shows on the port, and at least one shows there.
pub const COUNT_MISMATCH: &str = "listener_count_mismatch";

#[cfg(target_os = "macos")]
mod macos;

mod listeners;
mod netstat;
mod pcblist;
mod proc_net;
mod reconcile;

#[cfg(any(target_os = "macos", test))]
pub(crate) use netstat::{lsof_owned_sockets, netstat_listeners};
#[cfg(test)]
use pcblist::{
    INP_IPV4, INPCB_LOCAL_V4, INPCB_LPORT, INPCB_VFLAG, TCPCB_STATE, TCPS_LISTEN, XSO_INPCB,
    XSO_TCPCB,
};
#[cfg(any(target_os = "macos", test))]
pub(crate) use pcblist::{PcbList, parse_pcblist_n};
#[cfg(any(target_os = "linux", test))]
pub(crate) use proc_net::parse_proc_net;
#[cfg(any(target_os = "linux", test))]
use proc_net::{Listener, judge};
#[cfg(any(target_os = "macos", test))]
pub(crate) use reconcile::reconcile;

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
