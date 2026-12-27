use super::*;

impl TokenStore {
    /// The token, created when no file exists (never replacing one).
    pub fn load_or_create(&self) -> io::Result<String> {
        match self.read() {
            Ok(token) => return Ok(token),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        self.write_new(false)
    }

    /// Replace the token. Running front doors use the new one at once.
    pub fn rotate(&self) -> io::Result<String> {
        self.write_new(true)
    }

    pub(super) fn write_new(&self, replace: bool) -> io::Result<String> {
        use std::os::unix::fs::DirBuilderExt;
        let directory = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("the token file has no directory"))?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        let token = http::new_token()?;
        let mut temporary = tempfile::Builder::new()
            .prefix(".front-door-token-")
            .tempfile_in(directory)?;
        temporary
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
        temporary.write_all(token.as_bytes())?;
        temporary.write_all(b"\n")?;
        temporary.as_file().sync_all()?;
        if replace {
            temporary.persist(&self.path).map_err(|error| error.error)?;
        } else {
            // Never overwrites: a racing creator's token wins.
            match temporary.persist_noclobber(&self.path) {
                Ok(_) => {}
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                    return self.read();
                }
                Err(error) => return Err(error.error),
            }
        }
        Ok(token)
    }
}
