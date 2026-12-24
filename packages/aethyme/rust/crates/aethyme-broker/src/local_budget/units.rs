//! Building and validating budget units.

use super::*;

impl Units {
    pub(super) fn values(self) -> [i64; 9] {
        [
            self.time_ms,
            self.memory_bytes,
            self.disk_bytes,
            self.model_requests,
            self.input_tokens,
            self.output_tokens,
            self.spend_microunits,
            self.slots,
            self.previews,
        ]
    }

    pub(super) fn from_values(v: [i64; 9]) -> Self {
        Self {
            time_ms: v[0],
            memory_bytes: v[1],
            disk_bytes: v[2],
            model_requests: v[3],
            input_tokens: v[4],
            output_tokens: v[5],
            spend_microunits: v[6],
            slots: v[7],
            previews: v[8],
        }
    }

    pub(super) fn validate(self) -> Result<(), BudgetError> {
        if self.values().iter().any(|v| *v < 0 || *v > i64::MAX / 4096) {
            return Err(BudgetError::Invalid("unit bounds".into()));
        }
        Ok(())
    }

    pub(super) fn zero(self) -> bool {
        self == Self::default()
    }
}
