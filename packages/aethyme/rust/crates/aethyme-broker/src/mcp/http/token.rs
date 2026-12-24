use super::*;

/// Extra argv elements and an extra environment variable for a server.
pub type TokenDelivery = (Vec<String>, Option<(String, String)>);

/// Hand `token` to a server per `auth`: extra argv elements (a flag and the
/// path of a 0600 file written in `directory`, which must be a private 0700
/// directory) and an extra environment variable. The token itself never
/// goes into argv.
pub fn deliver_token(
    auth: &HttpAuth,
    token: Option<&str>,
    directory: &Path,
) -> io::Result<TokenDelivery> {
    match (auth, token) {
        (HttpAuth::BearerFile { flag }, Some(token)) => {
            let path = directory.join(TOKEN_FILE);
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)?;
            file.write_all(token.as_bytes())?;
            Ok((
                vec![flag.clone(), path.to_string_lossy().into_owned()],
                None,
            ))
        }
        (HttpAuth::BearerEnv { name }, Some(token)) => {
            Ok((Vec::new(), Some((name.clone(), token.to_string()))))
        }
        _ => Ok((Vec::new(), None)),
    }
}
