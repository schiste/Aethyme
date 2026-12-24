//! The worktree a command acts on and its checked files.

use super::{Checked, Failure, Options, Workspace};
use crate::environments::compile::{CompileContext, EnvironmentOwner};
use crate::environments::spec::HostEnvironmentsFile;
use crate::environments::validate::validate;
use crate::environments::{ENVIRONMENTS_FILE, load_host_file, load_repository_file};
use crate::exit_status;

pub(in crate::environments) fn workspace(options: &Options) -> Result<Workspace, Failure> {
    let start = match &options.repo {
        Some(path) => path.clone(),
        None => std::env::current_dir().map_err(|error| environment_failure(error.to_string()))?,
    };
    let repo = crate::GitRepo::discover(&start).map_err(|error| Failure {
        code: "not_a_checkout",
        message: format!("env requires a git checkout: {error}"),
        next_action: "run inside a repository checkout or pass --repo <path>".into(),
        exit: exit_status::ENVIRONMENT,
    })?;
    Ok(Workspace {
        worktree_root: repo.root().to_path_buf(),
        repo,
    })
}

pub(in crate::environments) fn environment_failure(message: String) -> Failure {
    Failure {
        code: "io_error",
        message,
        next_action: "check file permissions and retry".into(),
        exit: exit_status::ENVIRONMENT,
    }
}

pub(in crate::environments) fn check(workspace: &Workspace) -> Result<Checked, Failure> {
    let loaded = load_repository_file(&workspace.worktree_root)
        .map_err(|error| environment_failure(format!("{ENVIRONMENTS_FILE}: {error}")))?
        .ok_or_else(|| Failure {
            code: "not_configured",
            message: format!("{ENVIRONMENTS_FILE} does not exist in this checkout"),
            next_action: format!(
                "create {ENVIRONMENTS_FILE} with schema = 1 and at least one [[profiles]] table"
            ),
            exit: exit_status::REFUSED,
        })?;
    let (host_label, host_loaded) =
        load_host_file().map_err(|error| environment_failure(format!("host settings: {error}")))?;
    let mut diagnostics = Vec::new();
    let host = match host_loaded.value {
        Ok(host) => host,
        Err(diagnostic) => {
            diagnostics.push(*diagnostic);
            HostEnvironmentsFile::default()
        }
    };
    let file = match loaded.value {
        Ok(file) => {
            diagnostics.extend(validate(&file, &host, ENVIRONMENTS_FILE, &host_label));
            Some(file)
        }
        Err(diagnostic) => {
            diagnostics.push(*diagnostic);
            None
        }
    };
    Ok(Checked {
        file,
        host,
        host_label,
        digest: loaded.digest,
        diagnostics,
    })
}

pub(in crate::environments) fn compile_context(
    workspace_root: &Workspace,
    file_digest: &str,
) -> CompileContext {
    let repo = &workspace_root.repo;
    let fingerprint = crate::console::worktree_fingerprint(&workspace_root.worktree_root);
    let commit = repo.head_commit().ok();
    let committed = commit
        .as_deref()
        .and_then(|commit| repo.blob_at(commit, ENVIRONMENTS_FILE));
    let dirty = match committed {
        Some(text) => {
            format!(
                "{:x}",
                <sha2::Sha256 as sha2::Digest>::digest(text.as_bytes())
            ) != file_digest
        }
        None => true,
    };
    CompileContext {
        repository: crate::gates::git_origin_fingerprint(repo),
        owner: EnvironmentOwner::Worktree {
            fingerprint: fingerprint.clone(),
        },
        worktree_fingerprint: fingerprint,
        source_commit: commit,
        source_dirty: dirty,
        source_digest: file_digest.to_string(),
    }
}
