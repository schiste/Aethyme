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
