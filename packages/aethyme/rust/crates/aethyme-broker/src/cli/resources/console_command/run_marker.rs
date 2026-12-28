//! The runtime marker and progress lines of a supervised console.

use super::*;

/// Write the marker for a granted lease and return the environment that
/// points the served process at it.
pub(super) fn publish_console_marker(
    grant: &crate::HostResourceGrant,
    checkout: &ConsoleCheckout,
    allow_parallel: bool,
    json: bool,
    marker_path: &mut Option<PathBuf>,
) -> Result<std::collections::BTreeMap<String, String>, std::io::Error> {
    let marker = crate::ConsoleRuntimeMarker::for_grant(
        grant,
        &checkout.repository,
        &checkout.worktree_root,
        checkout.config.mode,
        checkout.identity.canonical,
        allow_parallel,
        &crate::console_revision(&checkout.repo).map_err(|error| {
            std::io::Error::other(format!("cannot identify console revision: {error}"))
        })?,
    )?;
    let path = crate::write_console_marker(&marker)?;
    *marker_path = Some(path.clone());
    announce_console_marker(&marker, &path, json);
    Ok(std::collections::BTreeMap::from([
        (
            crate::CONSOLE_MARKER_ENV.to_string(),
            path.display().to_string(),
        ),
        (
            crate::CONSOLE_MARKER_DIGEST_ENV.to_string(),
            marker.marker_digest.clone(),
        ),
    ]))
}

fn announce_console_marker(marker: &crate::ConsoleRuntimeMarker, path: &Path, json: bool) {
    if json {
        eprintln!(
            "{}",
            serde_json::json!({
                "type": "console_marker",
                "marker": {
                    "path": path,
                    "digest": marker.marker_digest,
                    "repository": marker.repository,
                    "branch": marker.branch,
                    "commit": marker.commit,
                    "dirty": marker.dirty,
                    "worktree": marker.worktree,
                    "port": marker.port,
                    "canonical": marker.canonical,
                    "parallel": marker.parallel,
                    "integration_branch": marker.integration_branch,
                    "integration_head": marker.integration_head,
                    "integration_relation": marker.integration_relation,
                    "ahead_commits": marker.ahead_commits,
                    "behind_commits": marker.behind_commits,
                },
            })
        );
    } else {
        eprintln!(
            "console: source={} branch={} commit={} dirty={} canonical={} integration={} port={} marker={}",
            marker.worktree,
            marker.branch,
            marker.commit,
            if marker.dirty { "yes" } else { "no" },
            if marker.canonical { "yes" } else { "no" },
            marker.integration_relation.as_str(),
            marker.port,
            path.display()
        );
    }
}

pub(super) fn print_console_run_event(message: &str, request_id: &str, json: bool) {
    if json {
        eprintln!(
            "{}",
            serde_json::json!({
                "type": "console_run_event",
                "request_id": request_id,
                "message": message,
            })
        );
    } else {
        eprintln!("console: {message}");
    }
}
