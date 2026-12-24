//! The deny-only marker a broker leaves in Git common metadata.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use super::{BROKER_MANAGED_GRAPH_MARKER, refused};

/// Record that this Git common directory belongs to a mutable broker. This
/// operation only adds a restriction; it never grants a producer write access.
/// Snapshot opens must not call it. Marker contents are diagnostic, not authority.
pub fn mark_broker_managed_graph(git_common_dir: &Path) -> io::Result<()> {
    let common = git_common_dir.canonicalize()?;
    let marker = common.join(BROKER_MANAGED_GRAPH_MARKER);
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
    {
        Ok(mut file) => {
            file.write_all(b"aethyme-broker-managed-graph/v1\n")?;
            file.sync_all()?;
            // Opening/syncing a directory through std is not portable to
            // Windows. The marker file itself is flushed on every platform;
            // directory-entry durability is additionally requested on Unix.
            #[cfg(unix)]
            fs::File::open(&common)?.sync_all()?;
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(marker)?;
            if metadata.is_file() && !metadata.file_type().is_symlink() {
                Ok(())
            } else {
                Err(refused("managed-graph marker is not a regular file"))
            }
        }
        Err(error) => Err(error),
    }
}
