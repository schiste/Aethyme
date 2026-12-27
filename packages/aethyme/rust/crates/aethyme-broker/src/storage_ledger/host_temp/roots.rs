//! Which temporary roots are read, and the keys their names get.

use super::*;

/// The host temp folders, canonical, each once: the per-user temp folder
/// (macOS) and `/tmp`. Never `$TMPDIR`: a broker-run command's is its own
/// run directory.
pub fn default_roots() -> Vec<TempRoot> {
    #[cfg(target_os = "macos")]
    let user_temp = darwin_user_temp_dir();
    #[cfg(not(target_os = "macos"))]
    let user_temp: Option<PathBuf> = None;
    let candidates = user_temp
        .map(|path| TempRoot {
            kind: TempKind::UserTemp,
            path,
        })
        .into_iter()
        .chain(std::iter::once(TempRoot {
            kind: TempKind::SystemTmp,
            path: PathBuf::from("/tmp"),
        }));
    let mut seen = BTreeSet::new();
    candidates
        .into_iter()
        .filter_map(|root| {
            let path = fs::canonicalize(&root.path).ok()?;
            seen.insert(path.clone()).then_some(TempRoot {
                kind: root.kind,
                path,
            })
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn darwin_user_temp_dir() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    let mut buffer = vec![0u8; 1024];
    // SAFETY: the buffer is writable for its length; confstr writes at most
    // that many bytes, NUL included, and returns the length it needed.
    let needed = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    };
    if needed == 0 || needed > buffer.len() {
        return None;
    }
    buffer.truncate(needed - 1);
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(&buffer));
    path.is_absolute().then_some(path)
}

/// The per-host salt of the entry keys, created once (mode 0600) beside the
/// reading, so a key cannot be matched against the hash of a common name.
pub(super) fn salt(directory: &Path) -> io::Result<Vec<u8>> {
    use std::io::{Read as _, Write as _};
    use std::os::unix::fs::OpenOptionsExt as _;
    let path = directory.join(SALT_FILE);
    if let Ok(bytes) = fs::read(&path)
        && !bytes.is_empty()
    {
        return Ok(bytes);
    }
    let mut bytes = [0u8; 32];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    match options.open(&path) {
        Ok(mut file) => {
            file.write_all(&bytes)?;
            Ok(bytes.to_vec())
        }
        // Another worker created it first: use that one.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => fs::read(&path),
        Err(error) => Err(error),
    }
}

pub(super) fn name_key(salt: &[u8], name: &std::ffi::OsStr) -> String {
    use sha2::Digest as _;
    use std::os::unix::ffi::OsStrExt as _;
    let mut hasher = sha2::Sha256::new();
    hasher.update(salt);
    hasher.update(name.as_bytes());
    let mut key = format!("{:x}", hasher.finalize());
    key.truncate(16);
    key
}
