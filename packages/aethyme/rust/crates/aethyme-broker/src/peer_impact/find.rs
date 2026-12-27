//! Finding the peers a change affects.

use super::*;

impl Peer {
    pub(crate) fn new(session: &Session, changed: Vec<String>) -> Self {
        Self {
            id: session.id,
            base: session
                .diff_base
                .clone()
                .or_else(|| session.adoption_base.clone()),
            changed,
        }
    }
}

/// `[leases] overlap_impact`: off unless a repository turns it on. On Aethyme's
/// own history (2026-11-05, 170 pairs of nearby changes) it fired on 5% of pairs,
/// and 6 of its 15 findings named no symbol the other change had touched. A
/// graph query also took about 1.1 s on that 539 MB store, on a host at load 30.
pub(crate) fn enabled(main_root: &Path) -> bool {
    crate::merge::repository_config_text(main_root)
        .and_then(|text| text.parse::<toml::Value>().ok())
        .and_then(|value| {
            value
                .get("leases")?
                .get("overlap_impact")
                .and_then(toml::Value::as_bool)
        })
        .unwrap_or(false)
}

/// Findings for `path`.
pub(crate) fn find(
    main_root: &Path,
    path: &str,
    my_base: Option<&str>,
    peers: &[Peer],
    deadline: Instant,
) -> Vec<Finding> {
    let Some(revision) = graph_revision(main_root) else {
        return Vec::new();
    };
    let main = GitRepo::at_known_root(main_root);
    let mut findings = Vec::new();
    for peer in peers.iter().take(MAX_SESSIONS) {
        if findings.len() >= MAX_FINDINGS || Instant::now() >= deadline {
            break;
        }
        // A file the session itself changes is a same-file overlap.
        if peer.changed.is_empty() || peer.changed.iter().any(|file| file == path) {
            continue;
        }
        let Some(base) = peer.base.as_deref() else {
            continue;
        };
        let mut files = peer.changed.clone();
        files.push(path.to_string());
        if !unchanged_since(&main, &revision, base, &files)
            || my_base.is_some_and(|mine| !unchanged_since(&main, &revision, mine, &files))
        {
            continue;
        }
        if let Some(found) =
            direct_dependency(main_root, &revision, path, peer.id, &peer.changed, deadline)
        {
            findings.push(found);
        }
    }
    findings
}
