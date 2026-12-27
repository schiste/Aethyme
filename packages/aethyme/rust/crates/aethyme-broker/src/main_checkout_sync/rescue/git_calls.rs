//! Running Git for a rescue.

use super::*;

impl<'a> Ctx<'a> {
    pub(super) fn new(checkout: &GitRepo, folder: &'a Path) -> Outcome<Self> {
        let common = checkout.git_common_dir()?;
        let index_dir = common.join("aethyme-broker/indexes");
        std::fs::create_dir_all(&index_dir)?;
        Ok(Self {
            folder,
            common,
            index_dir,
            temp: RefCell::new(Vec::new()),
        })
    }

    pub(super) fn private_path(&self, stem: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = self.index_dir.join(format!(
            "{stem}-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        self.temp.borrow_mut().push(path.clone());
        path
    }

    pub(super) fn call(
        &self,
        args: &[&str],
        index: Option<&Path>,
        stdin: Option<&[u8]>,
        owned_group: bool,
        env: &[(&str, &OsStr)],
    ) -> Outcome<std::process::Output> {
        Ok(run_snapshot_git(
            &SnapshotGitCall {
                cwd: self.folder,
                env,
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
    ) -> Outcome<Vec<u8>> {
        let output = self.call(args, index, stdin, owned_group, &[])?;
        if !output.status.success() {
            return Err(Refusal::new(
                "git_failed",
                format!(
                    "git {} failed: {}",
                    args.iter()
                        .find(|arg| !arg.starts_with('-'))
                        .copied()
                        .unwrap_or(""),
                    String::from_utf8_lossy(&output.stderr)
                        .lines()
                        .next()
                        .unwrap_or("")
                ),
            ));
        }
        Ok(output.stdout)
    }
}
