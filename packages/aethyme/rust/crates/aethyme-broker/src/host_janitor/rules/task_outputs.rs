//! The rule for task outputs.

use super::*;

/// Claude Code background-task output files: exactly
/// `<agent temp>/<project>/<session>/tasks/<file>`, never inside the
/// scratchpads (`s/`), never inside an Aethyme-owned directory. The agent
/// temp root and every project, session and `tasks` directory on the way
/// must be trusted (`distrust` names why one is not, `missing` included).
pub fn task_outputs(
    agent_temp: &Path,
    cutoff_ms: u64,
    deadline: Instant,
    aethyme_owned: &dyn Fn(&str) -> bool,
    distrust: &dyn Fn(&Path) -> Option<&'static str>,
    out: &mut Discovery,
) {
    let rule = RuleId::TaskOutput;
    match distrust(agent_temp) {
        None => {}
        Some("missing") => return,
        Some(reason) => {
            out.skip(rule, agent_temp, format!("untrusted_directory ({reason})"));
            return;
        }
    }
    let mut files = Vec::new();
    let mut bytes = 0_u64;
    let trusted = |path: &Path, out: &mut Discovery| match distrust(path) {
        None => true,
        Some("missing") => false,
        Some(reason) => {
            out.skip(rule, path, format!("untrusted_directory ({reason})"));
            false
        }
    };
    for (project_name, project) in child_directories(agent_temp) {
        if project_name == "s" || aethyme_owned(&project_name) || !trusted(&project, out) {
            continue;
        }
        for (session_name, session) in child_directories(&project) {
            if aethyme_owned(&session_name) || !trusted(&session, out) {
                continue;
            }
            let tasks = session.join("tasks");
            if !trusted(&tasks, out) {
                continue;
            }
            if Instant::now() >= deadline {
                out.deadline_hit = true;
                out.skip(rule, &tasks, WalkStop::Deadline.reason());
                break;
            }
            for entry in fs::read_dir(&tasks).into_iter().flatten().flatten() {
                let path = entry.path();
                let Ok(metadata) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if metadata.is_file() && mtime_ms(&metadata) < cutoff_ms {
                    bytes = bytes.saturating_add(metadata.len());
                    files.push(path);
                }
            }
        }
    }
    if !files.is_empty() {
        out.candidates.push(Candidate {
            rule,
            root: agent_temp.to_path_buf(),
            path: agent_temp.to_path_buf(),
            bytes,
            files: files.len() as u64,
            cutoff_ms,
            removal: Removal::Files(files),
        });
    }
}

/// Whether `path` lies under `root` through plain directories only (the
/// root itself is trusted: it is an exact configured path).
pub fn link_free_below(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let Some(relative) = relative.to_str() else {
        return false;
    };
    crate::storage_ledger::evict::link_free(root, relative)
}
