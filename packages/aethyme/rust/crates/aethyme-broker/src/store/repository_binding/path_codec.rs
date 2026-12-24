//! Encode and decode stored paths.

use super::*;

pub(super) fn encode_path(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect()
    }
    #[cfg(not(any(unix, windows)))]
    {
        path.to_string_lossy().as_bytes().to_vec()
    }
}

pub(super) fn decode_optional_path(
    bytes: Option<Vec<u8>>,
    encoding: Option<&str>,
) -> Result<Option<PathBuf>, BrokerError> {
    let Some(bytes) = bytes else {
        return Ok(None);
    };
    let expected = current_path_encoding();
    if encoding != Some(expected) {
        return Err(invalid_binding(format!(
            "path encoding {:?} cannot be read as {expected}",
            encoding
        )));
    }
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        Ok(Some(PathBuf::from(OsString::from_vec(bytes))))
    }
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        if bytes.len() % 2 != 0 {
            return Err(invalid_binding("odd UTF-16 path byte count".to_owned()));
        }
        let words = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
        Ok(Some(PathBuf::from(OsString::from_wide(
            &words.collect::<Vec<_>>(),
        ))))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let path = String::from_utf8(bytes)
            .map_err(|_| invalid_binding("path is not UTF-8".to_owned()))?;
        Ok(Some(PathBuf::from(path)))
    }
}

pub(super) fn invalid_binding(message: impl Into<String>) -> BrokerError {
    BrokerError::InvalidRepositoryWorktreeBinding(message.into())
}
