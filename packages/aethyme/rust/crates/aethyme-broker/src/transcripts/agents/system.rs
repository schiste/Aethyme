//! The probe that reads the live process table.

use super::*;

impl AgentProbe for SystemAgents {
    fn codex_command_lines(&mut self) -> Result<Vec<String>, String> {
        let table = crate::session_holder::ProcessTable::snapshot()
            .ok_or("the process table is unavailable")?;
        Ok(table
            .processes_matching(is_codex)
            .into_iter()
            .map(|(_, args)| args)
            .collect())
    }

    fn claude_processes(&mut self) -> Result<Vec<ClaudeProcess>, String> {
        let table = crate::session_holder::ProcessTable::snapshot()
            .ok_or("the process table is unavailable")?;
        let processes = table.processes_matching(is_claude);
        if processes.is_empty() {
            return Ok(Vec::new());
        }
        #[cfg(target_os = "linux")]
        {
            let mut found = Vec::new();
            for (pid, args) in processes {
                let cwd = match std::fs::read_link(format!("/proc/{pid}/cwd")) {
                    Ok(cwd) => Some(cwd),
                    // Exited since the snapshot: no longer live.
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => None,
                };
                found.push(ClaudeProcess { cwd, args });
            }
            Ok(found)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let pids: Vec<i64> = processes.iter().map(|(pid, _)| *pid).collect();
            let cwds = crate::session_holder::working_directories(
                &pids,
                std::time::Duration::from_secs(5),
            )
            .ok_or("working directories of agent processes are unavailable")?;
            Ok(processes
                .into_iter()
                .map(|(pid, args)| ClaudeProcess {
                    cwd: cwds
                        .iter()
                        .find(|(cwd_pid, _)| *cwd_pid == pid)
                        .map(|(_, cwd)| PathBuf::from(cwd)),
                    args,
                })
                .collect())
        }
    }
}
