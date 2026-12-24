//! A stable reading of the serving pointer.

use super::{
    SERVING_FILE, SERVING_OWNER_MAX_BYTES, ServingPointerSnapshot, home, io, open_serving_pointer,
    serving_file_identity,
};
use std::io::{self, Read};
use std::path::Path;

impl ServingPointerSnapshot {
    pub(in crate::environments) fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }

    pub(in crate::environments) fn exists(&self) -> bool {
        self.identity.is_some()
    }

    pub(in crate::environments) fn is_current(
        &self,
        root: &Path,
        repository: &str,
        shared_name: &str,
    ) -> io::Result<bool> {
        let current =
            serving_pointer_snapshot(root, repository, shared_name, self.default_owner.as_deref())?;
        Ok(self.identity == current.identity && self.owner == current.owner)
    }
}

/// Read the serving owner without changing the on-disk owner format. An
/// absent pointer retains the original first-slot fallback for older and
/// first-start installations.
pub(in crate::environments) fn serving_pointer_snapshot(
    root: &Path,
    repository: &str,
    shared_name: &str,
    default_owner: Option<&str>,
) -> io::Result<ServingPointerSnapshot> {
    let path = home(root, repository, shared_name).join(SERVING_FILE);
    let file = match open_serving_pointer(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(ServingPointerSnapshot {
                owner: default_owner.map(str::to_string),
                default_owner: default_owner.map(str::to_string),
                identity: None,
                _file: None,
            });
        }
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !metadata.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "serving pointer is not a regular file",
        ));
    }
    if metadata.len() > SERVING_OWNER_MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "serving pointer exceeds the 4096-byte limit",
        ));
    }
    let identity = serving_file_identity(&metadata)?;
    let mut contents = Vec::new();
    file.try_clone()?
        .take(SERVING_OWNER_MAX_BYTES + 1)
        .read_to_end(&mut contents)?;
    if contents.len() as u64 > SERVING_OWNER_MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "serving pointer exceeds the 4096-byte limit",
        ));
    }
    let contents = String::from_utf8(contents)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok(ServingPointerSnapshot {
        owner: Some(contents.trim().to_string()),
        default_owner: default_owner.map(str::to_string),
        identity: Some(identity),
        _file: Some(file),
    })
}
