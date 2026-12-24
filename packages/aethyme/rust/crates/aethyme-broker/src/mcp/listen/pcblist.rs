use super::*;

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
pub(super) const XINPGEN_LEN: usize = 24;

/// `xi_kind` of the `xinpcb_n` (addresses, ports) and `xtcpcb_n` (state)
/// records that describe one TCP socket.
pub(super) const XSO_INPCB: u32 = 0x10;

pub(super) const XSO_TCPCB: u32 = 0x20;

/// Offsets inside those records (XNU `in_pcb.h` and `tcp_var.h`).
pub(super) const INPCB_LPORT: usize = 18;

pub(super) const INPCB_VFLAG: usize = 48;

pub(super) const INPCB_LOCAL_V4: usize = 80;

pub(super) const TCPCB_STATE: usize = 36;

pub(super) const INPCB_MIN: usize = INPCB_LOCAL_V4 + 4;

pub(super) const TCPCB_MIN: usize = TCPCB_STATE + 4;

/// `inp_vflag` bit for an IPv4 socket and `t_state` of a listening socket.
pub(super) const INP_IPV4: u8 = 1;

pub(super) const TCPS_LISTEN: i32 = 1;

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
