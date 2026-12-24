//! Size scan states and empty records.

use super::*;

impl SizeScan {
    pub fn measures(self) -> bool {
        matches!(self, Self::Measure)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Recorded => "recorded",
            Self::Measure => "measure",
        }
    }
}

impl Default for SizeRecords {
    fn default() -> Self {
        Self {
            schema_version: SIZE_RECORD_SCHEMA_VERSION,
            records: BTreeMap::new(),
        }
    }
}
