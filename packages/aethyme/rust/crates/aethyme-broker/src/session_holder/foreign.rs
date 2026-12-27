//! Agents working in a worktree they do not hold.

use super::*;

/// The working directories of `pids`, from one bounded `lsof`, or `None` when
/// `lsof` is missing, fails or overruns `budget`. Only agent runtimes are
/// asked about: a system-wide listing took over 800 ms on a busy host, while
/// the co-tenant #393 describes was an agent launched inside the worktree.
pub(crate) fn working_directories(
    pids: &[i64],
    budget: std::time::Duration,
) -> Option<Vec<(i64, String)>> {
    if pids.is_empty() {
        return Some(Vec::new());
    }
    let pid_list = pids
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    // `lsof` lives in /usr/sbin, which a non-login PATH often omits.
    let program = ["/usr/sbin/lsof", "/usr/bin/lsof"]
        .into_iter()
        .find(|path| std::path::Path::new(path).is_file())
        .unwrap_or("lsof");
    let mut command = Command::new(program);
    command.args(["-a", "-d", "cwd", "-Fpn", "-w", "-p", &pid_list]);
    let output = crate::bounded_output::output_within(&mut command, budget)
        .ok()
        .flatten()?;
    // lsof exits 1 when some process could not be inspected; its output is
    // still the complete list of those it could.
    let text = String::from_utf8_lossy(&output.stdout);
    let mut cwds = Vec::new();
    let mut pid = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix('p') {
            pid = value.parse().ok();
        } else if let (Some(value), Some(pid)) = (line.strip_prefix('n'), pid) {
            cwds.push((pid, value.to_string()));
        }
    }
    Some(cwds)
}

/// The agent processes, other than its holder, whose working directory is
/// inside a session's worktree. `sessions` pairs each live session with its
/// worktree path and recorded holder. A process that is not an agent runtime
/// and has none as an ancestor -- an editor, the operator's own shell -- is not
/// a co-tenant. With no recorded holder, two or more agents are.
pub fn find_foreign(
    table: &ProcessTable,
    cwds: &[(i64, String)],
    sessions: &[(i64, String, Option<AgentProcess>)],
) -> Vec<ForeignAgents> {
    let roots: Vec<(i64, std::path::PathBuf, &Option<AgentProcess>)> = sessions
        .iter()
        .filter(|(_, worktree, _)| !worktree.is_empty())
        .map(|(id, worktree, holder)| {
            let path = std::path::Path::new(worktree);
            (
                *id,
                std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
                holder,
            )
        })
        .collect();
    let mut found: std::collections::BTreeMap<i64, Vec<AgentProcess>> = Default::default();
    for (pid, cwd) in cwds {
        let cwd = std::path::Path::new(cwd);
        let Some((session_id, _, _)) = roots.iter().find(|(_, root, _)| cwd.starts_with(root))
        else {
            continue;
        };
        let Some(agent) = table.agent_root(*pid) else {
            continue;
        };
        let agents = found.entry(*session_id).or_default();
        if !agents.contains(&agent) {
            agents.push(agent);
        }
    }
    let mut report = Vec::new();
    for (session_id, _, holder) in &roots {
        let Some(agents) = found.remove(session_id) else {
            continue;
        };
        let foreign: Vec<AgentProcess> = match holder {
            Some(holder) => agents.into_iter().filter(|agent| agent != holder).collect(),
            None if agents.len() > 1 => agents,
            None => Vec::new(),
        };
        if !foreign.is_empty() {
            report.push(ForeignAgents {
                session_id: *session_id,
                holder: (*holder).clone(),
                foreign,
            });
        }
    }
    report
}

/// `session.foreign-process` advice for the given live sessions, or `None`
/// when the working-directory scan could not finish within its budget.
pub(crate) fn foreign_process_advice(
    store: &crate::BrokerStore,
    sessions: &[(i64, String)],
) -> Option<Vec<crate::StatusAdvice>> {
    if sessions.is_empty() {
        return Some(Vec::new());
    }
    let table = ProcessTable::snapshot()?;
    let cwds = working_directories(&table.agent_pids(), FOREIGN_SCAN_BUDGET)?;
    let sessions: Vec<(i64, String, Option<AgentProcess>)> = sessions
        .iter()
        .map(|(id, worktree)| {
            let holder = recorded_holder(store, *id).ok().flatten();
            (*id, worktree.clone(), holder)
        })
        .collect();
    Some(
        find_foreign(&table, &cwds, &sessions)
            .into_iter()
            .map(|found| {
                let others = found
                    .foreign
                    .iter()
                    .map(|agent| format!("pid {} ({})", agent.pid, abbreviate(&agent.command)))
                    .collect::<Vec<_>>()
                    .join(", ");
                let held_by = found.holder.as_ref().map_or_else(
                    || "no recorded holder".to_string(),
                    |holder| format!("held by pid {}", holder.pid),
                );
                crate::StatusAdvice {
                    id: "session.foreign-process",
                    severity: crate::StatusAdviceSeverity::Warning,
                    reason: "an agent process that does not hold this session is working in its worktree",
                    summary: format!(
                        "session {}'s worktree is in use by {others}, which does not hold it \
                         ({held_by}); two agents driving one session can overwrite each \
                         other's pushes",
                        found.session_id
                    ),
                    session_id: Some(found.session_id),
                    queue_entry_id: None,
                    evidence: found
                        .foreign
                        .iter()
                        .map(|agent| format!("pid {} started {}", agent.pid, agent.started))
                        .collect(),
                    commands: Vec::new(),
                }
            })
            .collect(),
    )
}
