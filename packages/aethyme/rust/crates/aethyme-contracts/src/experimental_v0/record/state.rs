//! Reading orthogonal state fields.

use super::*;

impl StateReading<'_> {
    /// True only for a known reading of exactly `value`.
    pub fn is(&self, value: &str) -> bool {
        matches!(self, Self::Known(known) if *known == value)
    }
}

impl Record {
    /// Read a state field.
    ///
    /// # Panics
    ///
    /// If `field` is not a state field of this record's schema: that is a bug
    /// in the caller, not a property of the record.
    pub fn state(&self, field: &str) -> StateReading<'_> {
        let Some(FieldSpec {
            kind: FieldKind::State(known),
            ..
        }) = self.schema.field(field)
        else {
            panic!("{field:?} is not a state field of {}", self.schema.name);
        };
        match self.object.get(field) {
            None => StateReading::Unknown,
            Some(Value::String(value)) if value == UNKNOWN_STATE => StateReading::Unknown,
            Some(Value::String(value)) if known.contains(&value.as_str()) => {
                StateReading::Known(value)
            }
            Some(Value::String(value)) => StateReading::Unrecognized(value),
            Some(_) => unreachable!("decode checked that state fields are strings"),
        }
    }
}
