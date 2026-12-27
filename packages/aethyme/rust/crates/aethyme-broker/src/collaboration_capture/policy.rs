//! Operation ids, capture policy and retention boundaries.

use super::*;

impl OperationId {
    pub fn parse(text: &str) -> Result<Self, CaptureError> {
        let valid = (1..=128).contains(&text.len())
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'));
        if valid {
            Ok(Self(text.to_string()))
        } else {
            Err(CaptureError::InvalidOperationId {
                text: text.to_string(),
            })
        }
    }

    /// A new random ID (`cap-` and 128 random bits).
    pub fn mint() -> Result<Self, CaptureError> {
        use std::io::Read;
        let mut bytes = [0u8; 16];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut bytes))
            .map_err(|source| CaptureError::Io {
                path: PathBuf::from("/dev/urandom"),
                source,
            })?;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Self(format!("cap-{hex}")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl CapturePolicy {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Advisory => "advisory",
            Self::Required => "required",
        }
    }
}
