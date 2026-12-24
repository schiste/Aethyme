//! The running system as a process host.

use super::*;

impl Host for SystemHost {
    fn activity(&mut self, pids: &[i64]) -> BTreeMap<i64, Activity> {
        let mut out = BTreeMap::new();
        if pids.is_empty() {
            return out;
        }
        let list = pids
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let Ok(crate::bounded_output::LimitedOutput::Completed(output)) =
            crate::bounded_output::output_limited(
                std::process::Command::new(crate::system_programs::ps()).args([
                    "-ww",
                    "-p",
                    &list,
                    "-o",
                    "pid=,tty=,time=",
                ]),
                Duration::from_secs(2),
                1024 * 1024,
            )
        else {
            return out;
        };
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let [pid, tty, time] = fields[..] else {
                continue;
            };
            let Ok(pid) = pid.parse::<i64>() else {
                continue;
            };
            out.insert(
                pid,
                Activity {
                    cpu_seconds: parse_cpu_seconds(time),
                    tty_idle_ms: tty_idle_ms(tty),
                },
            );
        }
        out
    }

    fn table(&mut self) -> Option<Vec<ProcRow>> {
        crate::resource_pressure::capture_proc_rows()
    }

    #[cfg(unix)]
    fn signal(&mut self, pid: i64, kill: bool) -> Result<(), std::io::Error> {
        let pid = libc::pid_t::try_from(pid)
            .map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
        if pid <= 1 {
            return Err(std::io::Error::from_raw_os_error(libc::EINVAL));
        }
        let signal = if kill { libc::SIGKILL } else { libc::SIGTERM };
        // SAFETY: `pid` is one positive, exact process id that `apply`
        // re-verified against a fresh process table immediately before this
        // call; a positive pid addresses a single process, never a group.
        if unsafe { libc::kill(pid, signal) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    #[cfg(not(unix))]
    fn signal(&mut self, _pid: i64, _kill: bool) -> Result<(), std::io::Error> {
        Err(std::io::Error::other("signals are unsupported here"))
    }

    fn pause(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}
