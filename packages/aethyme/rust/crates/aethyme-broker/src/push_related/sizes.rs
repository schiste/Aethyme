//! Asking Git for blob sizes.

use super::*;

/// Object sizes by `git cat-file --batch-check`; `u64::MAX` for a missing object.
pub(crate) fn blob_sizes(root: &Path, oids: &[[u8; 20]]) -> Result<Vec<u64>, String> {
    if oids.is_empty() {
        return Ok(Vec::new());
    }
    SizeProbe::spawn(root)?.sizes(oids)
}

impl SizeProbe {
    pub(super) fn spawn(root: &Path) -> Result<Self, String> {
        let child = git_in(root)
            .args(["cat-file", "--batch-check=%(objectsize)"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("cannot start git cat-file: {error}"))?;
        Ok(Self { child: Some(child) })
    }

    pub(super) fn sizes(mut self, oids: &[[u8; 20]]) -> Result<Vec<u64>, String> {
        use std::io::{BufRead as _, Write as _};
        if oids.is_empty() {
            return Ok(Vec::new());
        }
        let mut child = self.child.take().ok_or("git cat-file was already used")?;
        let mut stdin = child.stdin.take().ok_or("git cat-file has no stdin")?;
        let request: String = oids
            .iter()
            .map(|oid| {
                let mut line = oid
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                line.push('\n');
                line
            })
            .collect();
        let writer = std::thread::spawn(move || stdin.write_all(request.as_bytes()));
        // Read exactly one line per oid instead of waiting for the end of the
        // stream. Another child spawned at the same moment on another thread
        // can inherit this pipe's write end (Rust sets close-on-exec on
        // macOS after `pipe()`, not atomically), so the stream may not end
        // when `stdin` is closed.
        let stdout = child.stdout.take().ok_or("git cat-file has no stdout")?;
        let mut lines = std::io::BufReader::new(stdout).lines();
        let mut sizes: Vec<u64> = Vec::with_capacity(oids.len());
        for _ in oids {
            match lines.next() {
                Some(Ok(line)) => sizes.push(line.trim().parse().unwrap_or(u64::MAX)),
                _ => break,
            }
        }
        child.kill().ok();
        child.wait().ok();
        writer.join().ok();
        if sizes.len() != oids.len() {
            return Err("git cat-file --batch-check returned the wrong number of sizes".into());
        }
        Ok(sizes)
    }
}

impl Drop for SizeProbe {
    fn drop(&mut self) {
        // Unused (no overlay was needed): do not leave the reader waiting.
        if let Some(mut child) = self.child.take() {
            child.kill().ok();
            child.wait().ok();
        }
    }
}
