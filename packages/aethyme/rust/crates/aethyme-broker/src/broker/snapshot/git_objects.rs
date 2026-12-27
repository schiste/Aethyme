//! Writing commits and the empty tree.

use super::*;

impl<'a> Ctx<'a> {
    pub(super) fn commit(
        &self,
        tree: &str,
        parents: &[&str],
        message: &str,
    ) -> Result<String, SnapshotError> {
        let mut args = vec!["commit-tree", tree, "--no-gpg-sign"];
        for parent in parents {
            args.push("-p");
            args.push(parent);
        }
        args.extend(["-m", message]);
        let env: Vec<(&str, &OsStr)> = IDENTITY
            .iter()
            .map(|(key, value)| (*key, OsStr::new(*value)))
            .collect();
        let output = self.call(&args, None, None, false, &env)?;
        if !output.status.success() {
            return Err(SnapshotError::git_failure(format!(
                "git commit-tree failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    pub(super) fn empty_tree(&self) -> Result<String, SnapshotError> {
        Ok(String::from_utf8_lossy(&self.bytes(
            &["hash-object", "-t", "tree", "-w", "--stdin"],
            None,
            Some(b""),
            false,
        )?)
        .trim()
        .to_string())
    }
}
