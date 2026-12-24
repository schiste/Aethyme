use super::*;

pub(super) struct KeyInputs<'a> {
    pub(super) entry: &'a Entry,
    pub(super) caller: &'a Caller,
    pub(super) copy_root: Option<&'a Path>,
    pub(super) resolution: &'a Resolution,
    pub(super) cwd: &'a Path,
    pub(super) env_file_identity: Option<&'a str>,
    pub(super) source_identity: Option<&'a str>,
    pub(super) lockfile_identity: Option<&'a str>,
    /// Every variable the server receives.
    pub(super) environment: &'a [(OsString, OsString)],
    pub(super) source: Option<&'a Path>,
}

/// `<copy>/relative` for paths inside the chosen copy, else the path.
pub(super) fn normalized(path: &str, copy_root: Option<&Path>) -> String {
    match copy_root.and_then(|root| Path::new(path).strip_prefix(root).ok()) {
        Some(relative) => format!("<copy>/{}", relative.to_string_lossy()),
        None => path.to_string(),
    }
}

/// HMAC of the `env_allow` values the caller has, under the host secret.
pub(super) fn env_values_identity(entry: &Entry, caller: &Caller) -> String {
    let mut names = entry.env_allow.clone();
    names.sort();
    names.dedup();
    let mut message = b"env-values-v1\0".to_vec();
    for name in &names {
        message.extend_from_slice(name.as_bytes());
        message.push(b'=');
        match caller.variable(name) {
            Some(value) => {
                message.push(b'1');
                message.extend_from_slice(value.as_encoded_bytes());
            }
            None => message.push(b'0'),
        }
        message.push(0);
    }
    secret::hmac_hex(&caller.key_secret, &message)
}

/// HMAC of every variable the server receives, names and values, sorted.
pub(super) fn environment_identity(environment: &[(OsString, OsString)], secret: &[u8]) -> String {
    let mut pairs: Vec<&(OsString, OsString)> = environment.iter().collect();
    pairs.sort();
    let mut message = b"environment-v1\0".to_vec();
    for (name, value) in pairs {
        message.extend_from_slice(name.as_encoded_bytes());
        message.push(b'=');
        message.extend_from_slice(value.as_encoded_bytes());
        message.push(0);
    }
    secret::hmac_hex(secret, &message)
}
