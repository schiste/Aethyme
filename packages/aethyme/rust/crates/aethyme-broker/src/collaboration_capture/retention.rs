//! How long a capture is retained.

use super::*;

impl RetentionBoundary {
    pub(super) fn until_ms(self) -> Option<i64> {
        match self {
            Self::UntilReleased => None,
            Self::UntilMs(ms) => Some(ms),
        }
    }

    pub(super) fn from_until_ms(value: Option<i64>) -> Self {
        value.map_or(Self::UntilReleased, Self::UntilMs)
    }

    pub(crate) fn describe(self) -> String {
        match self {
            Self::UntilReleased => "until_released".into(),
            Self::UntilMs(ms) => format!("until_ms:{ms}"),
        }
    }
}

impl CaptureRequest {
    pub(super) fn digest(&self) -> String {
        let canonical = format!(
            "aethyme capture request v0\0{}\0{}\0{}\0{}",
            self.base.as_str(),
            self.result.as_str(),
            self.policy.as_str(),
            self.retention.describe()
        );
        Sha256::digest(canonical.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}
