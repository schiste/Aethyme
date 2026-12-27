//! Reading refs and making commits for a rescue.

use super::*;

impl<'a> Ctx<'a> {
    pub(super) fn text(&self, args: &[&str], index: Option<&Path>) -> Outcome<String> {
        Ok(
            String::from_utf8_lossy(&self.bytes(args, index, None, false)?)
                .trim()
                .to_string(),
        )
    }

    pub(super) fn ref_exists(&self, reference: &str) -> Outcome<bool> {
        let output = self.call(
            &["rev-parse", "--verify", "--quiet", reference],
            None,
            None,
            false,
            &[],
        )?;
        Ok(output.status.success())
    }

    pub(super) fn commit(&self, tree: &str, parent: &str, message: &str) -> Outcome<String> {
        let env: Vec<(&str, &OsStr)> = IDENTITY
            .iter()
            .map(|(key, value)| (*key, OsStr::new(*value)))
            .collect();
        let output = self.call(
            &[
                "commit-tree",
                tree,
                "--no-gpg-sign",
                "-p",
                parent,
                "-m",
                message,
            ],
            None,
            None,
            false,
            &env,
        )?;
        if !output.status.success() {
            return Err(Refusal::new(
                "git_failed",
                format!(
                    "git commit-tree failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}
