//! Cleaning up a slot.

use super::*;

impl ExactTreeVerificationSlot {
    pub(super) fn cleanup_checked(&mut self) -> Result<(), BrokerOpError> {
        if let Some(reason) = removable_volume_unavailable_reason(&self.path) {
            return Err(BrokerError::Io {
                path: self.path.clone(),
                source: std::io::Error::new(std::io::ErrorKind::NotFound, reason),
            }
            .into());
        }
        match std::fs::symlink_metadata(&self.path) {
            Ok(metadata) if !metadata.is_dir() => {
                return Err(BrokerError::Io {
                    path: self.path.clone(),
                    source: std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "verification slot is not a directory; retained for inspection",
                    ),
                }
                .into());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(BrokerError::Io {
                    path: self.path.clone(),
                    source,
                }
                .into());
            }
        }
        let repository = GitRepo::discover(&self.repository_root)?;
        // Inventory includes absent/prunable registrations. Unknown inventory
        // must not be treated as permission for a recursive filesystem delete.
        let target = cleanup_path_identity(&self.path)?;
        let mut registered = false;
        for entry in repository.worktree_inventory()? {
            if cleanup_path_identity(&entry.path)? == target {
                registered = true;
                break;
            }
        }
        if registered {
            // A Git refusal (including another owner's lock) is authoritative.
            // Never bypass it with remove_dir_all or an orphan fallback.
            repository.worktree_remove_registered(&self.path, true)?;
        } else {
            match std::fs::remove_dir_all(&self.path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(BrokerError::Io {
                        path: self.path.clone(),
                        source,
                    }
                    .into());
                }
            }
        }
        match std::fs::symlink_metadata(&self.path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(BrokerError::Io {
                path: self.path.clone(),
                source,
            }
            .into()),
            Ok(_) => Err(BrokerError::Io {
                path: self.path.clone(),
                source: std::io::Error::new(
                    std::io::ErrorKind::DirectoryNotEmpty,
                    "verification slot survived cleanup; retained for inspection",
                ),
            }
            .into()),
        }
    }
}
