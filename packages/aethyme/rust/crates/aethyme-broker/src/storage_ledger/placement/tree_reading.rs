//! Listing and hashing a tree.

use super::*;

impl Listing {
    /// The compared entries, with each file's size and digest from `digests`
    /// (in `files` order).
    pub(super) fn entries(&self, digests: Vec<(u64, [u8; 32])>) -> BTreeMap<PathBuf, Entry> {
        let mut entries = BTreeMap::new();
        for (relative, _) in &self.directories {
            entries.insert(relative.clone(), Entry::Directory);
        }
        for (relative, target) in &self.links {
            entries.insert(relative.clone(), Entry::Link(target.clone()));
        }
        for (file, (bytes, sha256)) in self.files.iter().zip(digests) {
            entries.insert(file.relative.clone(), Entry::File { bytes, sha256 });
        }
        entries
    }
}

/// List every entry under `root`, never following a link; `Ok(None)` when
/// `deadline` passed first.
pub(super) fn list_tree(root: &Path, deadline: Instant) -> io::Result<Option<Listing>> {
    let mut listing = Listing {
        listed_at_ns: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos() as i128),
        ..Listing::default()
    };
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        if Instant::now() >= deadline {
            return Ok(None);
        }
        let path = root.join(&relative);
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            listing.links.push((relative, fs::read_link(&path)?));
        } else if metadata.is_dir() {
            for child in fs::read_dir(&path)? {
                pending.push(relative.join(child?.file_name()));
            }
            listing.directories.push((relative, metadata.permissions()));
        } else if metadata.is_file() {
            listing.files.push(Listed {
                relative,
                stamp: stamp(&metadata),
            });
        } else {
            return Err(io::Error::other(format!(
                "{} is not a file, directory or link",
                path.display()
            )));
        }
    }
    Ok(Some(listing))
}

/// Run `work` on every file of `files` with up to [`COPY_THREADS`] threads,
/// each with its own read buffer; the results in `files` order, the first
/// error, or `Ok(None)` when `deadline` passed first. The command's
/// telemetry recorder is handed to every thread.
pub(super) fn for_each_file<R: Send>(
    files: &[Listed],
    deadline: Instant,
    work: &(dyn Fn(&Listed, &mut [u8]) -> io::Result<R> + Sync),
) -> io::Result<Option<Vec<R>>> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    if files.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let recorder = crate::phase_telemetry::active();
    let threads = COPY_THREADS.clamp(1, files.len());
    type Part<T> = io::Result<Option<Vec<(usize, T)>>>;
    let parts: Vec<Part<R>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                let recorder = recorder.clone();
                let (next, stop) = (&next, &stop);
                scope.spawn(move || -> Part<R> {
                    let _installed = recorder.map(crate::phase_telemetry::install);
                    let mut buffer = vec![0_u8; COPY_BUFFER];
                    let mut done = Vec::new();
                    loop {
                        if stop.load(Ordering::Relaxed) {
                            return Ok(Some(done));
                        }
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(file) = files.get(index) else {
                            return Ok(Some(done));
                        };
                        if Instant::now() >= deadline {
                            stop.store(true, Ordering::Relaxed);
                            return Ok(None);
                        }
                        match work(file, &mut buffer[..]) {
                            Ok(result) => done.push((index, result)),
                            Err(error) => {
                                stop.store(true, Ordering::Relaxed);
                                return Err(error);
                            }
                        }
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err(io::Error::other("a copy thread panicked")))
            })
            .collect()
    });
    let mut results = Vec::with_capacity(files.len());
    let mut out_of_time = false;
    for part in parts {
        match part? {
            Some(done) => results.extend(done),
            None => out_of_time = true,
        }
    }
    if out_of_time || results.len() != files.len() {
        return Ok(None);
    }
    results.sort_unstable_by_key(|(index, _)| *index);
    Ok(Some(
        results.into_iter().map(|(_, result)| result).collect(),
    ))
}

/// A file's size and SHA-256, read once.
pub(super) fn hash_file(path: &Path, buffer: &mut [u8]) -> io::Result<(u64, [u8; 32])> {
    use sha2::Digest as _;
    let mut file = fs::File::open(path)?;
    let mut hasher = sha2::Sha256::new();
    let mut bytes = 0_u64;
    loop {
        let read = file.read(buffer)?;
        if read == 0 {
            break;
        }
        bytes += read as u64;
        hasher.update(&buffer[..read]);
    }
    Ok((bytes, hasher.finalize().into()))
}
