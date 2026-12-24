//! Walking from a root to a parent directory without following links.

use super::*;

impl Root {
    /// The normal components of `path` below the root; anything else
    /// (`..`, `.`, an absolute remainder) is refused.
    pub(super) fn components(&self, path: &Path) -> io::Result<Vec<CString>> {
        let relative = path
            .strip_prefix(&self.path)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path is outside its root"))?;
        let mut names = Vec::new();
        for component in relative.components() {
            match component {
                Component::Normal(name) => names.push(c_name(name)?),
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "path has a non-normal component",
                    ));
                }
            }
        }
        if names.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path names the root itself",
            ));
        }
        Ok(names)
    }

    /// Open the directory holding `path` and return it with the entry's
    /// name. With `create`, missing directories are made with mode 0700.
    pub fn parent_of(&self, path: &Path, create: bool) -> io::Result<(Dir, CString)> {
        let mut names = self.components(path)?;
        let name = names.pop().expect("components is never empty");
        let mut current: Option<OwnedFd> = None;
        for component in &names {
            let parent = current
                .as_ref()
                .map_or(self.fd.as_raw_fd(), |fd| fd.as_raw_fd());
            let opened = match open_directory_at(parent, component) {
                Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                    // SAFETY: `parent` is an open directory descriptor and
                    // `component` a valid NUL-terminated name.
                    let made = unsafe { libc::mkdirat(parent, component.as_ptr(), 0o700) };
                    if made < 0 {
                        let error = io::Error::last_os_error();
                        if error.kind() != io::ErrorKind::AlreadyExists {
                            return Err(error);
                        }
                    }
                    open_directory_at(parent, component)?
                }
                other => other?,
            };
            let stat = fstat(&opened)?;
            if stat.st_dev as u64 != self.device {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "path crosses a mount point",
                ));
            }
            current = Some(opened);
        }
        let fd = match current {
            Some(fd) => fd,
            None => self.fd.try_clone()?,
        };
        Ok((
            Dir {
                fd,
                device: self.device,
            },
            name,
        ))
    }
}
