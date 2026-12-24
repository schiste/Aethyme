//! Deserialization that re-validates a [`SourceRange`](super::SourceRange).

use serde::Deserialize;

use super::SourceRange;

impl<'de> Deserialize<'de> for SourceRange {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            start_line: u32,
            end_line: u32,
        }
        let raw = Raw::deserialize(d)?;
        SourceRange::new(raw.start_line, raw.end_line).map_err(serde::de::Error::custom)
    }
}
