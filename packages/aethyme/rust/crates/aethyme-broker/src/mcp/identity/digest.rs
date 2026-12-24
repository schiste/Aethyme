use super::*;

/// A file's content digest, a symlink's target, or a marker. Files over 64
/// MiB are identified by their size.
pub fn content_digest(path: &Path) -> String {
    match path.symlink_metadata() {
        Ok(metadata) if metadata.file_type().is_symlink() => std::fs::read_link(path)
            .map(|target| format!("link:{}", target.to_string_lossy()))
            .unwrap_or_else(|_| "link:?".into()),
        Ok(metadata) if metadata.is_file() && metadata.len() > LARGE_FILE => {
            format!("large:{}", metadata.len())
        }
        Ok(metadata) if metadata.is_file() => {
            let mut hasher = Sha256::new();
            match std::fs::File::open(path) {
                Ok(mut file) => {
                    let mut buffer = [0u8; 64 * 1024];
                    loop {
                        match file.read(&mut buffer) {
                            Ok(0) => break,
                            Ok(read) => hasher.update(&buffer[..read]),
                            Err(_) => return "unreadable".into(),
                        }
                    }
                    format!("{:x}", hasher.finalize())
                }
                Err(_) => "unreadable".into(),
            }
        }
        Ok(_) => "dir".into(),
        Err(_) => "absent".into(),
    }
}

/// Every file's relative path and content under `root` (skipping `.git` and
/// `node_modules`), within `limits`.
pub fn walk_tree_identity(root: &Path, limits: &Limits) -> Result<String, String> {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    let mut total: u64 = 0;
    while let Some(dir) = pending.pop() {
        let entries =
            std::fs::read_dir(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name == ".git" || name == "node_modules" {
                continue;
            }
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                pending.push(path);
            } else {
                total = total.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
                files.push(path);
            }
            if files.len() > limits.max_files || total > limits.max_bytes {
                return Err(too_large(root, limits));
            }
        }
    }
    files.sort();
    let mut hasher = Sha256::new();
    hasher.update(b"walk-v1\0");
    for file in files {
        let relative = file.strip_prefix(root).unwrap_or(&file);
        hasher.update(relative.to_string_lossy().as_bytes());
        hasher.update(b"\0");
        hasher.update(content_digest(&file).as_bytes());
        hasher.update(b"\0");
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Digest of every lockfile directly in `root`, or `None` when it has none.
pub fn lockfile_digest(root: &Path) -> Option<String> {
    let mut hasher = Sha256::new();
    let mut any = false;
    for name in LOCKFILES {
        let path = root.join(name);
        if path.is_file() {
            any = true;
            hasher.update(name.as_bytes());
            hasher.update(b"\0");
            hasher.update(content_digest(&path).as_bytes());
            hasher.update(b"\0");
        }
    }
    any.then(|| format!("{:x}", hasher.finalize()))
}
