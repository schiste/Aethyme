//! Private files and directories of an installation.

use super::*;

pub(super) fn private_file(metadata: &Metadata, uid: u32, links: u64) -> io::Result<()> {
    if !metadata.is_file()
        || metadata.uid() != uid
        || metadata.mode() & 0o077 != 0
        || !(1..=links).contains(&metadata.nlink())
        || metadata.len() > MAX_FILE_BYTES
    {
        return Err(invalid(
            "service file is not a bounded private owned regular file",
        ));
    }
    Ok(())
}

pub(crate) fn existing(path: &Path, uid: u32) -> io::Result<Option<(Vec<u8>, Metadata)>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    private_file(&metadata, uid, 2)?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(invalid("service file grew beyond the read budget"));
    }
    Ok(Some((bytes, metadata)))
}

pub(super) fn directory(path: &Path, uid: u32, private: bool) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    let forbidden = if private { 0o077 } else { 0o022 };
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & forbidden != 0 {
        return Err(invalid(
            "service directory is linked, unowned or has unsafe permissions",
        ));
    }
    Ok(())
}

pub(super) fn ensure_directories(
    home: &Path,
    relative: &Path,
    uid: u32,
    private: bool,
) -> io::Result<PathBuf> {
    directory(home, uid, false)?;
    let mut path = home.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(invalid(
                "service directory must stay under the reviewed home",
            ));
        };
        path.push(name);
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        directory(&path, uid, false)?;
    }
    directory(&path, uid, private)?;
    Ok(path)
}
