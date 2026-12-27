//! The Git context a snapshot is taken in.

use super::*;

/// The Git context of one snapshot or restore.
pub(super) struct Ctx<'a> {
    pub(super) folder: &'a Path,
    pub(super) common: PathBuf,
    pub(super) env: Vec<(&'static str, OsString)>,
    pub(super) index_dir: PathBuf,
    pub(super) temp: TempFiles,
}

pub(super) const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "aethyme"),
    ("GIT_AUTHOR_EMAIL", "aethyme@localhost"),
    ("GIT_COMMITTER_NAME", "aethyme"),
    ("GIT_COMMITTER_EMAIL", "aethyme@localhost"),
];

impl<'a> Ctx<'a> {
    pub(super) fn new(folder: &'a Path, orphan: Option<&Orphan>) -> Result<Self, SnapshotError> {
        let (env, common) = match orphan {
            Some(orphan) => (
                vec![
                    ("GIT_DIR", orphan.common_dir.clone().into_os_string()),
                    ("GIT_WORK_TREE", folder.as_os_str().to_owned()),
                ],
                orphan.common_dir.clone(),
            ),
            None => (Vec::new(), GitRepo::discover(folder)?.git_common_dir()?),
        };
        let index_dir = common.join("aethyme-broker/indexes");
        std::fs::create_dir_all(&index_dir)?;
        Ok(Self {
            folder,
            common,
            env,
            index_dir,
            temp: TempFiles::default(),
        })
    }

    pub(super) fn call(
        &self,
        args: &[&str],
        index: Option<&Path>,
        stdin: Option<&[u8]>,
        owned_group: bool,
        extra_env: &[(&str, &OsStr)],
    ) -> Result<std::process::Output, SnapshotError> {
        let mut env: Vec<(&str, &OsStr)> = self
            .env
            .iter()
            .map(|(key, value)| (*key, value.as_os_str()))
            .collect();
        env.extend_from_slice(extra_env);
        Ok(run_snapshot_git(
            &SnapshotGitCall {
                cwd: self.folder,
                env: &env,
                index,
                stdin,
                owned_group,
            },
            args,
        )?)
    }

    /// Stdout of a command that must succeed.
    pub(super) fn bytes(
        &self,
        args: &[&str],
        index: Option<&Path>,
        stdin: Option<&[u8]>,
        owned_group: bool,
    ) -> Result<Vec<u8>, SnapshotError> {
        let output = self.call(args, index, stdin, owned_group, &[])?;
        if !output.status.success() {
            return Err(SnapshotError::git_failure(format!(
                "git {} failed: {}",
                args.first().copied().unwrap_or(""),
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(output.stdout)
    }

    pub(super) fn text(
        &self,
        args: &[&str],
        index: Option<&Path>,
    ) -> Result<String, SnapshotError> {
        Ok(
            String::from_utf8_lossy(&self.bytes(args, index, None, false)?)
                .trim()
                .to_string(),
        )
    }
}
