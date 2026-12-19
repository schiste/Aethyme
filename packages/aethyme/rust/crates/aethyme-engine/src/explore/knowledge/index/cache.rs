use super::*;
use std::path::PathBuf;

// Linked checkouts share the Git common directory, but never a visibility map.
fn identity(root: &Path) -> Option<PathBuf> {
    let git = root.join(".git");
    if git.is_dir() {
        return git.canonicalize().ok();
    }
    if !git.is_file() {
        return Some(root.to_owned());
    }
    let out = std::process::Command::new("git")
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Path::new(
        std::str::from_utf8(&out.stdout)
            .ok()?
            .trim_end_matches(['\r', '\n']),
    )
    .canonicalize()
    .ok()
}

#[cfg(unix)]
fn location(root: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let common = identity(root)?;
    let loc = super::super::super::symbol_index::default_location(&common)?;
    let dir = loc.ancestors().nth(3)?.join("knowledge-docs-v4");
    if !dir.is_absolute() || dir.starts_with(root) {
        return None;
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .ok()?;
    let meta = dir.symlink_metadata().ok()?;
    if !meta.is_dir()
        || meta.mode() & 0o077 != 0
        || meta.uid() != std::fs::metadata(std::env::var_os("HOME")?).ok()?.uid()
    {
        return None;
    }
    let file = dir.join(loc.file_stem()?).with_extension("sqlite");
    if let Ok(m) = file.symlink_metadata()
        && (!m.is_file() || m.nlink() != 1 || m.uid() != meta.uid() || m.len() > 64 * 1024 * 1024)
    {
        return None;
    }
    Some(file)
}
#[cfg(not(unix))]
fn location(_: &Path) -> Option<PathBuf> {
    None
}

pub(super) fn open(root: &Path, deadline: Instant) -> Option<Connection> {
    let _span = span("knowledge_index_open");
    let path = location(root)?;
    let fresh = !path.exists();
    let db = Connection::open(path).ok()?;
    db.busy_timeout(Duration::from_millis(180)).ok()?;
    db.progress_handler(2000, Some(move || Instant::now() >= deadline));
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-2048; PRAGMA max_page_count=16384;",
    )
    .ok()?;
    if fresh
        || db
            .query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
            .ok()?
            == 0
    {
        super::schema::init(&db).ok()?;
    }
    Some(db)
}
