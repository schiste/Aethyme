//! Detached OpenSSH signatures. Only the operator chooses trust roots.
use super::*;
use std::io::Write;
use std::process::{Command, Stdio};

pub(super) fn statement(root: &Path, base: &str, candidate: &str, id: &str) -> Outcome<String> {
    let repo = root.canonicalize().map_err(|_| "unavailable")?;
    let path = repo.to_str().ok_or("invalid")?;
    Ok(format!(
        "aethyme-review-v1\n{}\n{base}\n{candidate}\n{id}\n",
        blake3::hash(path.as_bytes()).to_hex()
    ))
}

fn external(root: &Path, key: &str) -> Option<std::path::PathBuf> {
    let path = std::path::PathBuf::from(std::env::var_os(key)?);
    let meta = path.metadata().ok()?;
    (path.is_absolute()
        && path.canonicalize().ok()? == path
        && !path.starts_with(root.canonicalize().ok()?)
        && meta.is_file()
        && meta.len() <= 65536)
        .then_some(path)
}

pub(super) fn authorize(
    root: &Path,
    message: &str,
    id: &str,
    ctx: &mut store::policy::Context,
) -> Outcome<()> {
    let signers = external(root, "AETHYME_KNOWLEDGE_SIGNERS").ok_or("approval_required")?;
    let sig = external(root, "AETHYME_KNOWLEDGE_SIGNATURE").ok_or("approval_required")?;
    let reviewer = std::env::var("AETHYME_KNOWLEDGE_REVIEWER").map_err(|_| "approval_required")?;
    if reviewer.is_empty()
        || reviewer.len() > 128
        || !reviewer
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.@".contains(&c))
    {
        return Err("approval_required");
    }
    let mut child = Command::new("/usr/bin/ssh-keygen")
        .args([
            "-Y",
            "verify",
            "-n",
            "aethyme-review",
            "-I",
            &reviewer,
            "-f",
        ])
        .arg(signers)
        .arg("-s")
        .arg(sig)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "approval_required")?;
    let sent = child
        .stdin
        .take()
        .is_some_and(|mut w| w.write_all(message.as_bytes()).is_ok());
    if !child.wait().is_ok_and(|s| s.success()) || !sent {
        return Err("approval_required");
    }
    ctx.human_authorities.insert(reviewer.clone());
    ctx.approvals
        .insert((ctx.subject.clone(), id.into(), reviewer));
    Ok(())
}
