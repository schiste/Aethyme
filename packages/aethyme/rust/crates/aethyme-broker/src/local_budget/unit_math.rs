//! Comparing and combining budget units.

use super::*;

impl Units {
    pub(super) fn within(self, cap: Self) -> bool {
        self.values().iter().zip(cap.values()).all(|(a, b)| *a <= b)
    }

    pub(super) fn add(self, other: Self) -> Result<Self, BudgetError> {
        let mut v = self.values();
        for (a, b) in v.iter_mut().zip(other.values()) {
            *a = a.checked_add(b).ok_or(BudgetError::Arithmetic)?;
        }
        Ok(Self::from_values(v))
    }

    pub(super) fn subtract(self, other: Self) -> Result<Self, BudgetError> {
        if !other.within(self) {
            return Err(BudgetError::Arithmetic);
        }
        let mut v = self.values();
        for (a, b) in v.iter_mut().zip(other.values()) {
            *a -= b;
        }
        Ok(Self::from_values(v))
    }
}
