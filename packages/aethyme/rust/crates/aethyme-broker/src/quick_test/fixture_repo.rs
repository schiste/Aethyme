//! Creating the disposable repository and running Git in it.

use std::path::Path;

use super::{QuickTestError, TempRepo};

pub(super) fn git(cwd: &Path, args: &[&str]) -> Result<String, QuickTestError> {
    let output = crate::git::git_command()
        .args(args)
        .current_dir(cwd)
        .output()?;
    if !output.status.success() {
        return Err(QuickTestError::Git {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

impl TempRepo {
    pub(super) fn create() -> Result<Self, std::io::Error> {
        let storage = crate::test_storage::TestStorage::try_new()?;
        let path = storage.root().join("repository");
        if let Err(error) = std::fs::create_dir(&path) {
            crate::warn_unrecorded(
                "remove incomplete quick-test fixture storage",
                storage.close(),
            );
            return Err(error);
        }
        let path = match path.canonicalize() {
            Ok(path) => path,
            Err(error) => {
                crate::warn_unrecorded(
                    "remove incomplete quick-test fixture storage",
                    storage.close(),
                );
                return Err(error);
            }
        };
        Ok(Self {
            path,
            storage: Some(storage),
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn storage(&self) -> &crate::test_storage::TestStorage {
        self.storage.as_ref().expect("quick-test storage owner")
    }
}
