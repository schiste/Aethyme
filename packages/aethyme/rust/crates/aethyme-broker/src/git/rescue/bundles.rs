//! The recovery bundle of a branch.

use super::*;

impl GitRepo {
    /// Write a bundle holding `HEAD` minus everything `excluded` holds, so it
    /// restores into any clone that has those commits.
    pub fn create_recovery_bundle(&self, path: &Path, excluded: &[String]) -> Result<(), GitError> {
        let path = path.to_string_lossy();
        let mut args = vec!["bundle", "create", path.as_ref(), "HEAD", "--not"];
        args.extend(excluded.iter().map(String::as_str));
        run_git(&self.root, &args).map(|_| ())
    }

    /// Read a bundle back -- its format, and that every prerequisite commit
    /// exists in this repository -- and return the commits it carries as tips.
    pub fn verify_bundle(&self, path: &Path) -> Result<Vec<String>, GitError> {
        let path = path.to_string_lossy();
        run_git(&self.root, &["bundle", "verify", "--quiet", path.as_ref()])?;
        Ok(
            run_git(&self.root, &["bundle", "list-heads", path.as_ref()])?
                .lines()
                .filter_map(|line| line.split_whitespace().next())
                .map(str::to_string)
                .collect(),
        )
    }
}
