//! One small, validated generation for a single read-only stdio session.
//! The fast path checks actual bytes including every shard on every request.
use super::*;
use std::cell::RefCell;
use std::marker::PhantomData;
use std::path::PathBuf;
use std::rc::Rc;

const LIMIT: usize = 512 * 1024;
struct Generation {
    directory: PathBuf,
    manifest: Vec<u8>,
    blobs: BTreeMap<String, Vec<u8>>,
    snapshot: Snapshot,
}

thread_local! {
    static ACTIVE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static LAST: RefCell<Option<Generation>> = const { RefCell::new(None) };
}

/// Thread-affine. Dropping this guard releases the last decoded generation.
#[must_use]
pub struct ReadSession(PhantomData<Rc<()>>);

impl ReadSession {
    pub fn begin(root: &Path) -> Self {
        LAST.take();
        ACTIVE.set(Some(root.to_owned()));
        Self(PhantomData)
    }
}
impl Drop for ReadSession {
    fn drop(&mut self) {
        ACTIVE.take();
        LAST.take();
    }
}

pub(super) fn read(
    root: &Path,
    dir: &Path,
    bytes: Vec<u8>,
    cache: Option<&Path>,
) -> Result<Snapshot> {
    let get = |name: &str| read_file(root, &dir.join(name));
    if !ACTIVE.with_borrow(|p| p.as_deref() == Some(root)) || bytes.len() > LIMIT {
        return rebuild(&bytes, get, cache);
    }
    if let Some(old) = LAST.take()
        && old.directory == dir
        && old.manifest == bytes
    {
        for (name, original) in &old.blobs {
            if get(name)? != *original {
                return Err("edited or empty shard".into());
            }
        }
        let result = old.snapshot.clone();
        LAST.set(Some(old));
        return Ok(result);
    }
    let mut budget = LIMIT - bytes.len();
    let mut blobs = BTreeMap::new();
    let keep = |name: &str| {
        let raw = get(name)?;
        if let Some(left) = budget.checked_sub(raw.len()) {
            budget = left;
            blobs.insert(name.to_owned(), raw.clone());
        } else {
            budget = 0;
        }
        Ok(raw)
    };
    let snapshot = rebuild(&bytes, keep, cache)?;
    if budget > 0 && snapshot.entries.len() <= 512 && snapshot.manifest.shards.len() == blobs.len()
    {
        LAST.set(Some(Generation {
            directory: dir.to_owned(),
            manifest: bytes,
            blobs,
            snapshot: snapshot.clone(),
        }));
    }
    Ok(snapshot)
}

#[cfg(test)]
mod tests;
