//! Snapshotting the target of an audit.

use super::*;

pub(super) fn short(sha: &str) -> &str {
    &sha[..12.min(sha.len())]
}

pub(super) fn path_key(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

impl Broker {
    /// `ref=commit` for every ref cleanup provenance is judged against, sorted.
    /// The cleanup plan hashes this, so its digest pins the targets.
    pub(crate) fn cleanup_target_snapshot(&self) -> CleanupTargetSnapshot {
        let repo = self.repo_handle();
        let mut refs = BTreeSet::new();
        let mut delivery_targets = repo.head_commit().ok().map(|head| {
            refs.insert(format!("HEAD={head}"));
            vec![head]
        });
        let integration = crate::merge::PromoteConfig::load(&self.main_root_path()).branch;
        if let Some(commit) = repo.resolve_ref(&format!("refs/heads/{integration}")) {
            refs.insert(format!("refs/heads/{integration}={commit}"));
            if let Some(targets) = &mut delivery_targets {
                targets.push(commit);
            }
        }
        if let Some((upstream, commit)) = repo.tracking_upstream() {
            refs.insert(format!("{upstream}={commit}"));
            if let Some(targets) = &mut delivery_targets {
                targets.push(commit);
            }
        }
        if let Some(branch) = self.origin_default_branch() {
            for name in [
                format!("refs/heads/{branch}"),
                format!("refs/remotes/origin/{branch}"),
            ] {
                if let Some(commit) = repo.resolve_ref(&name) {
                    refs.insert(format!("{name}={commit}"));
                }
            }
        }
        if let Some(targets) = &mut delivery_targets {
            targets.sort();
            targets.dedup();
        }
        CleanupTargetSnapshot {
            refs: refs.into_iter().collect(),
            delivery_targets,
        }
    }

    pub(super) fn origin_default_branch(&self) -> Option<String> {
        self.repo_handle()
            .symbolic_ref("refs/remotes/origin/HEAD")
            .and_then(|head| {
                head.strip_prefix("refs/remotes/origin/")
                    .map(str::to_string)
            })
    }
}
