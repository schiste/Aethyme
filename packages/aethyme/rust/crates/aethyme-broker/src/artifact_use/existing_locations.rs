//! Reading an existing layout without creating any of it.

use super::*;

impl ArtifactUseLocations {
    pub(super) fn require_existing_unchanged(&self) -> io::Result<()> {
        let current = resolve_existing_locations(&self.primary_root, &self.checkout_root)?;
        if current != *self {
            return Err(invalid_marker(
                "artifact-use primary, checkout, or marker layout changed while claims were held",
            ));
        }
        Ok(())
    }
}

pub(super) fn open_existing_lock_readwrite(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    configure_nofollow(&mut options);
    let file = options.open(path)?;
    super::super::verify_named_lock_file(path, &file)?;
    Ok(file)
}
