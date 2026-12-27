//! Verifying a bundle and serializing the manifest.

use super::*;

pub(super) fn verify_recovery_bundle(
    repository: &GitRepo,
    bundle: &Path,
    expected_roots: &[(String, String)],
    deadline: Instant,
) -> Result<(), String> {
    let mut verify = crate::git::git_command();
    verify
        .args(["bundle", "verify", "--quiet"])
        .arg(bundle)
        .current_dir(repository.root())
        .env("GIT_OPTIONAL_LOCKS", "0");
    run_recovery_git_output_limited(&mut verify, deadline, "Git bundle verify")?;

    let mut list_heads = crate::git::git_command();
    list_heads
        .args(["bundle", "list-heads"])
        .arg(bundle)
        .current_dir(repository.root())
        .env("GIT_OPTIONAL_LOCKS", "0");
    let output =
        run_recovery_git_output_limited(&mut list_heads, deadline, "Git bundle list-heads")?;
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| "Git bundle list-heads returned non-UTF-8 output".to_owned())?;
    let mut advertised_roots = std::collections::BTreeSet::new();
    for line in text.lines() {
        if line.is_empty() {
            return Err("Git bundle list-heads returned an empty entry".into());
        }
        let mut fields = line.split_whitespace();
        let object = fields.next().unwrap_or_default();
        let name = fields.next().unwrap_or_default();
        if !valid_git_object_id(object) || name.is_empty() || fields.next().is_some() {
            return Err("Git bundle list-heads returned a malformed entry".into());
        }
        advertised_roots.insert((name.to_owned(), object.to_owned()));
    }
    for (name, object) in expected_roots {
        if !advertised_roots.contains(&(name.clone(), object.clone())) {
            return Err(format!("{BUNDLE_FILE} does not hold {name} at {object}"));
        }
    }
    if expected_roots.is_empty() {
        return Err(format!("{BUNDLE_FILE} has no reviewed roots"));
    }
    Ok(())
}

struct CappedArchiveBuffer {
    pub(super) bytes: Vec<u8>,
    pub(super) max_bytes: usize,
}

impl Write for CappedArchiveBuffer {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        if buffer.len() > self.max_bytes.saturating_sub(self.bytes.len()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "serialized recovery manifest exceeds its size bound",
            ));
        }
        self.bytes.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(super) fn serialize_recovery_manifest(
    manifest: &impl serde::Serialize,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut buffer = CappedArchiveBuffer {
        bytes: Vec::new(),
        max_bytes,
    };
    serde_json::to_writer_pretty(&mut buffer, manifest).map_err(|error| {
        format!("cannot serialize recovery manifest within its size bound: {error}")
    })?;
    Ok(buffer.bytes)
}
