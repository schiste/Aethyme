//! Writing answers and requesting the supervisor.

use super::*;

/// Store Git's answer beside what was observed *before* Git ran. A change
/// during the scan moves the counter past the stored one (the command
/// claimed it first), so the answer is then never reused.
pub(crate) fn write_answer(directory: &Path, observed: &Observed, files: &[String]) {
    let answer = Answer {
        token: observed.token.clone(),
        base: observed.base.clone(),
        index: observed.index.clone(),
        recorded_at_ms: now_ms(),
        files: files.to_vec(),
    };
    let Ok(bytes) = serde_json::to_vec(&answer) else {
        return;
    };
    hint(fs::create_dir_all(directory.join(ANSWERS)));
    hint(write_atomically(
        &directory.join(ANSWERS).join(&observed.key),
        &bytes,
    ));
}

pub(super) fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::other("unnamed watch file"))?;
    let temporary = path.with_file_name(format!(
        ".{name}.{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&temporary, bytes)?;
    fs::rename(&temporary, path).inspect_err(|_| {
        hint(fs::remove_file(&temporary));
    })
}

/// Start the host supervisor in the background, at most once per command.
/// The command does not wait for it: this command asked Git already, and
/// the next one finds the watcher.
pub(in super::super) fn request_supervisor() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let Some(root) = crate::environments::logs::environments_directory() else {
            return;
        };
        let Ok(executable) = std::env::current_exe() else {
            return;
        };
        std::thread::spawn(move || {
            hint(crate::environments::supervisor::ensure_running(
                &root,
                &executable,
            ));
        });
    });
}
