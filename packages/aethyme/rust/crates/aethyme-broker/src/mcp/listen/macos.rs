use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::{
    Listeners, PcbList, lsof_owned_sockets, netstat_listeners, parse_pcblist_n, reconcile,
};

mod listings;
mod pcb_table;

use listings::host_listeners;
use pcb_table::read_pcblist;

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
