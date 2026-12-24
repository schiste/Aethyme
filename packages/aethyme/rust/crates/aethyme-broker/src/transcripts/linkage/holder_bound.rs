//! Linking the transcripts of a holder as it is bound.

use super::*;

/// Record the links a newly bound holder implies. Best effort and silent:
/// a failure here only means the lane learns the link later (backfill) or
/// treats the transcript as unlinked. Does nothing at all unless archiving
/// is enabled on this host.
pub(crate) fn note_holder_bound(
    broker_db: &Path,
    session_id: i64,
    holder: &crate::session_holder::AgentProcess,
) {
    if crate::gc::background_process_is_suppressed() {
        return;
    }
    // Read once per process; disabled returns before touching anything.
    let Some((environment, config)) = super::super::host_settings() else {
        return;
    };
    if !config.archive {
        return;
    }
    let broker_db = fs::canonicalize(broker_db).unwrap_or_else(|_| broker_db.to_path_buf());
    #[allow(unused_mut)]
    let mut links = links_from_command(&broker_db, session_id, &holder.command);
    // Other hosts have no cheap per-process descriptor listing on this path;
    // the lane links those holders through its own open-file listing.
    #[cfg(target_os = "linux")]
    {
        if let Ok(pid) = u32::try_from(holder.pid)
            && pid > 0
        {
            let layout = environment.layout(config);
            for provider in &config.providers {
                let Some(root) = layout.open_root(*provider) else {
                    continue;
                };
                for path in super::super::open_files::pid_open_under(Path::new("/proc"), pid, &root)
                {
                    links.push(link_for_open_file(&broker_db, session_id, *provider, &path));
                }
            }
        }
    }
    if links.is_empty() {
        return;
    }
    let Ok(index) = Index::open(&environment.host_dir) else {
        return;
    };
    let now_ms = super::super::now_ms();
    for link in &links {
        super::super::best_effort(index.add_link(link, now_ms));
    }
}
