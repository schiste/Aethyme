//! Disposable repositories a plan is regenerated in.

use super::*;

impl ProposedRepository {
    pub(super) fn from_committed_head(
        repo: &Path,
        head: &str,
        work: &mut GraphLifecycleWork,
        performance: &mut GraphLifecycleObservability,
    ) -> Result<Self, String> {
        let started = std::time::Instant::now();
        work.disposable_clones += 1;
        let temporary = tempfile::Builder::new()
            .prefix("aethyme-graph-refresh-plan-")
            .tempdir()
            .map_err(|error| format!("create disposable graph plan directory: {error}"))?;
        let root = temporary.path().join("repository");
        let output = Command::new("git")
            .arg("clone")
            // --no-local: take objects through git's pack transport rather than copying
            // loose object files. A file copy races any repack of the source (such as
            // `git gc --auto` after a commit) and fails with "failed to copy file".
            .args(["--quiet", "--no-checkout", "--no-local"])
            .arg(repo)
            .arg(&root)
            .output()
            .map_err(|error| format!("materialize committed graph source: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "materialize committed graph source: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        git(
            &root,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "checkout",
                "--quiet",
                "--detach",
                head,
            ],
        )?;
        performance.source_snapshot.elapsed_us += started.elapsed().as_micros();
        Ok(Self {
            _temporary: temporary,
            root,
        })
    }
}

impl GraphMaterializationPlan {
    pub(super) fn build(repo_hint: &Path) -> Result<Self, String> {
        let status = GraphStatusInspector::inspect(repo_hint)?;
        if status.compatibility != GraphRefreshCompatibility::Compatible {
            return Err(format!(
                "graph materialization requires compatible committed graph authority; status is {:?}: {}",
                status.compatibility, status.next_action
            ));
        }
        if status.fragments.status != GraphIntegrityStatus::Passed {
            return Err(format!(
                "committed graph fragments do not match committed HEAD: {}; run `aethyme graph refresh plan --repo . --diff`",
                status
                    .diagnosis
                    .as_deref()
                    .unwrap_or("fragment authority is stale")
            ));
        }
        let repository = GitRepo::discover(repo_hint).map_err(|error| error.to_string())?;
        let validation_started = std::time::Instant::now();
        let committed_files = committed_graph_files(repository.root())?;
        let mut performance = status.performance;
        performance.fragment_validation.elapsed_us += validation_started.elapsed().as_micros();
        performance.fragment_validation.bytes_read += graph_files_bytes(&committed_files);
        Ok(Self {
            canonical_repository: status.canonical_repository,
            source_head: status.source.head_sha,
            fragment_status: status.fragments.status,
            action: status.derived_store.action,
            committed_files,
            work: status.work,
            performance,
            coverage: status.coverage,
        })
    }
}

impl ExactFragmentRepository {
    pub(super) fn from_committed_files(
        files: &BTreeMap<String, GraphFileBytes>,
    ) -> Result<Self, String> {
        let temporary = tempfile::Builder::new()
            .prefix("aethyme-graph-materialize-")
            .tempdir()
            .map_err(|error| format!("create exact fragment directory: {error}"))?;
        let root = temporary.path().join("repository");
        for (relative, file) in files {
            if !relative.starts_with(".aethyme/graph/")
                || Path::new(relative)
                    .components()
                    .any(|component| matches!(component, std::path::Component::ParentDir))
            {
                return Err(format!("invalid committed graph path {relative}"));
            }
            let target = root.join(relative);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("create exact fragment parent: {error}"))?;
            }
            std::fs::write(&target, &file.bytes)
                .map_err(|error| format!("write exact committed fragment {relative}: {error}"))?;
            set_mode(&target, &file.mode)?;
        }
        Ok(Self {
            _temporary: temporary,
            root,
        })
    }
}

impl BuiltPlan {
    pub(super) fn installed_version(&self) -> &str {
        &self.plan.installed.linked_engine_version
    }
}
