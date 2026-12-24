//! Running Git to name the repository.

use super::*;

pub(in crate::onboarding) fn run_git(repo_path: &Path, args: &[&str]) -> Option<String> {
    let stdout = run_git_bytes(repo_path, args)?;
    Some(String::from_utf8_lossy(&stdout).into_owned())
}

pub(in crate::onboarding) fn run_git_bytes(repo_path: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(output.stdout)
}

pub(in crate::onboarding) fn repository_name(repo_path: &Path) -> String {
    canonical_remote_repository_name(repo_path)
        .or_else(|| common_git_directory_repository_name(repo_path))
        .or_else(|| path_file_name(repo_path))
        .unwrap_or_default()
}

fn common_git_directory_repository_name(repo_path: &Path) -> Option<String> {
    let common = run_git(repo_path, &["rev-parse", "--git-common-dir"])?;
    let common = PathBuf::from(common.trim());
    let common = if common.is_relative() {
        repo_path.join(common)
    } else {
        common
    };
    let common = common.canonicalize().unwrap_or(common);
    if common.file_name().is_some_and(|name| name == ".git") {
        return common.parent().and_then(path_file_name);
    }
    path_file_name(&common).map(|name| name.strip_suffix(".git").unwrap_or(&name).to_string())
}
