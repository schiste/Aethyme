use super::*;

#[cfg(target_os = "linux")]
pub(super) const SOURCE: &str = "proc";

#[cfg(target_os = "macos")]
pub(super) const SOURCE: &str = "ps+procargs";

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) const SOURCE: &str = "ps";

/// Every process from `/proc`: real argv, parent, and the marker when the
/// environment is readable (this user's processes).
#[cfg(target_os = "linux")]
pub(super) fn snapshot(
    _set: &MatchSet,
    deadline: Instant,
) -> Result<(Vec<Process>, usize), String> {
    let entries = std::fs::read_dir("/proc").map_err(|error| format!("/proc: {error}"))?;
    let mut processes = Vec::new();
    let mut unreadable = 0;
    for entry in entries.flatten() {
        if Instant::now() > deadline {
            return Err("the process table could not be read within the budget".into());
        }
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<i64>().ok())
        else {
            continue;
        };
        let directory = entry.path();
        // `pid (comm) state ppid ...`: comm may hold spaces and parentheses.
        let Ok(stat) = std::fs::read_to_string(directory.join("stat")) else {
            continue;
        };
        let Some(ppid) = stat
            .rfind(')')
            .and_then(|end| stat[end + 1..].split_whitespace().nth(1))
            .and_then(|field| field.parse().ok())
        else {
            continue;
        };
        let cmdline = match std::fs::read(directory.join("cmdline")) {
            Ok(cmdline) => cmdline,
            // The process exited meanwhile.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                unreadable += 1;
                continue;
            }
        };
        let argv: Vec<String> = cmdline
            .split(|byte| *byte == 0)
            .filter(|word| !word.is_empty())
            .map(|word| String::from_utf8_lossy(word).into_owned())
            .collect();
        if argv.is_empty() {
            continue;
        }
        let marker = std::fs::read(directory.join("environ"))
            .ok()
            .and_then(|environment| marker_in(&environment));
        processes.push(Process {
            pid,
            ppid,
            argv,
            marker,
            readable: true,
        });
    }
    Ok((processes, unreadable))
}

#[cfg(not(target_os = "linux"))]
pub(super) fn ps_snapshot(deadline: Instant) -> Result<Vec<Process>, String> {
    let budget = deadline.saturating_duration_since(Instant::now());
    let mut command = std::process::Command::new(crate::system_programs::ps());
    command
        .args(["-A", "-ww", "-o", "pid=,ppid=,command="])
        .env("LC_ALL", "C");
    match crate::bounded_output::output_limited(&mut command, budget, 16 * 1024 * 1024) {
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) if output.status.success() => {
            Ok(parse_ps(&String::from_utf8_lossy(&output.stdout)))
        }
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) => {
            Err(format!("ps exited with {}", output.status))
        }
        Ok(crate::bounded_output::LimitedOutput::Deadline) => Err(format!(
            "ps did not finish within {} ms",
            budget.as_millis()
        )),
        Ok(crate::bounded_output::LimitedOutput::OutputLimit) => {
            Err("the process table was too large".into())
        }
        Err(error) => Err(format!("ps could not run: {error}")),
    }
}

/// One `ps` listing; the candidates' real argv and marker from
/// `KERN_PROCARGS2`.
#[cfg(target_os = "macos")]
pub(super) fn snapshot(set: &MatchSet, deadline: Instant) -> Result<(Vec<Process>, usize), String> {
    let mut processes = ps_snapshot(deadline)?;
    for process in &mut processes {
        if Instant::now() > deadline {
            return Err("the process table could not be read within the budget".into());
        }
        if set.managed_match(&process.argv).is_none() {
            continue;
        }
        match procargs::read(process.pid) {
            Some((argv, marker)) => {
                process.argv = argv;
                process.marker = marker;
            }
            None => process.readable = false,
        }
    }
    Ok((processes, 0))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn snapshot(
    _set: &MatchSet,
    deadline: Instant,
) -> Result<(Vec<Process>, usize), String> {
    ps_snapshot(deadline).map(|processes| (processes, 0))
}
