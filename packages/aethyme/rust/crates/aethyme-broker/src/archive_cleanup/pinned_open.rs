//! Opening the intent directory and re-checking its bindings.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn open_intent_directory(
    main_root: &Path,
    deadline: Instant,
) -> Result<Option<PinnedIntentDirectory>, String> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::Component;

    check_deadline(deadline)?;
    let canonical_root = fs::canonicalize(main_root)
        .map_err(|error| format!("cannot resolve broker repository root: {error}"))?;
    if !canonical_root.is_absolute() {
        return Err("broker repository root is not absolute".into());
    }
    let root_name = std::ffi::CString::new("/").expect("static root path has no NUL");
    let root_flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW;
    // SAFETY: `root_name` is NUL-terminated and the returned descriptor is
    // immediately owned below.
    let root_fd = unsafe { libc::open(root_name.as_ptr(), root_flags) };
    if root_fd < 0 {
        return Err(format!(
            "cannot safely open filesystem root for archive cleanup state: {}",
            io::Error::last_os_error()
        ));
    }
    // SAFETY: `open` returned a new owned descriptor.
    let mut directories = vec![unsafe { std::fs::File::from_raw_fd(root_fd) }];
    let mut bindings = Vec::new();
    for path_component in canonical_root.components() {
        let component = match path_component {
            Component::RootDir | Component::CurDir => continue,
            Component::Normal(component) => component,
            Component::ParentDir | Component::Prefix(_) => {
                return Err("broker repository root is not a normalized absolute path".into());
            }
        };
        check_deadline(deadline)?;
        let parent = directories
            .last()
            .expect("filesystem root descriptor exists");
        let name = std::ffi::CString::new(component.as_bytes())
            .map_err(|_| "broker repository root component contains NUL".to_owned())?;
        let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW;
        // SAFETY: the parent descriptor is pinned and `name` is one component.
        let child_fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
        if child_fd < 0 {
            return Err(format!(
                "cannot safely open broker repository root: {}",
                io::Error::last_os_error()
            ));
        }
        // SAFETY: `openat` returned a new owned descriptor.
        let child = unsafe { std::fs::File::from_raw_fd(child_fd) };
        let metadata = child
            .metadata()
            .map_err(|error| format!("cannot inspect broker repository root: {error}"))?;
        if !metadata.is_dir() {
            return Err("broker repository root contains a non-directory component".into());
        }
        bindings.push(IntentDirectoryBinding {
            parent_fd: parent.as_raw_fd(),
            name,
            device: metadata.dev(),
            inode: metadata.ino(),
        });
        directories.push(child);
    }
    for component in [".aethyme", "run", "archive-cleanup-intents"] {
        check_deadline(deadline)?;
        let parent = directories
            .last()
            .expect("repository root descriptor exists");
        let name = std::ffi::CString::new(component).expect("static component has no NUL");
        let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW;
        // SAFETY: the parent descriptor is pinned and `name` is one component.
        let child_fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
        if child_fd < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::NotFound {
                verify_intent_directory_bindings(&bindings)?;
                return Ok(None);
            }
            return Err(format!(
                "cannot safely open archive cleanup intent directory: {error}"
            ));
        }
        // SAFETY: `openat` returned a new owned descriptor.
        let child = unsafe { std::fs::File::from_raw_fd(child_fd) };
        let metadata = child
            .metadata()
            .map_err(|error| format!("cannot inspect archive cleanup intent directory: {error}"))?;
        if !metadata.is_dir() {
            return Err("archive cleanup intent path is not a real directory".into());
        }
        if component == "archive-cleanup-intents" {
            verify_owned_private(&metadata)?;
        }
        bindings.push(IntentDirectoryBinding {
            parent_fd: parent.as_raw_fd(),
            name,
            device: metadata.dev(),
            inode: metadata.ino(),
        });
        directories.push(child);
    }
    let directory_fd = directories
        .last()
        .expect("intent directory descriptor exists")
        .as_raw_fd();
    let directory_metadata = directories
        .last()
        .expect("intent directory descriptor exists")
        .metadata()
        .map_err(|error| format!("cannot inspect archive cleanup intent directory: {error}"))?;
    let directory = PinnedIntentDirectory {
        _directories: directories,
        bindings,
        directory_fd,
        identity: (directory_metadata.dev(), directory_metadata.ino()),
    };
    directory.ensure_binding()?;
    Ok(Some(directory))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl PinnedIntentDirectory {
    pub(super) fn ensure_binding(&self) -> Result<(), String> {
        use std::os::unix::fs::MetadataExt;

        let directory = self
            ._directories
            .last()
            .expect("intent directory descriptor exists");
        let metadata = directory
            .metadata()
            .map_err(|error| format!("cannot recheck archive cleanup intent directory: {error}"))?;
        if !metadata.is_dir()
            || (metadata.dev(), metadata.ino()) != self.identity
            || verify_owned_private(&metadata).is_err()
        {
            return Err("archive cleanup intent directory is no longer private and owned".into());
        }
        verify_intent_directory_bindings(&self.bindings)
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn verify_intent_directory_bindings(bindings: &[IntentDirectoryBinding]) -> Result<(), String> {
    for binding in bindings {
        if !named_directory_matches(binding)? {
            return Err("archive cleanup intent directory binding changed".into());
        }
    }
    Ok(())
}
