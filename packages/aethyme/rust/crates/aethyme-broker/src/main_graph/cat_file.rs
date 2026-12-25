//! Starting the long-lived blob reader.

use super::*;

impl CatFile {
    pub(crate) fn spawn(root: &Path) -> Result<Self, String> {
        let mut child = git_in(root)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("cannot start git cat-file: {error}"))?;
        let stdin = child.stdin.take().ok_or("git cat-file has no stdin")?;
        let stdout = child.stdout.take().ok_or("git cat-file has no stdout")?;
        Ok(Self {
            child,
            stdin,
            stdout: BufReader::with_capacity(1 << 20, stdout),
        })
    }
}
