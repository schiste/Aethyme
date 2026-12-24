//! Reading a budget verdict.

use super::*;

impl BudgetVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unset => "unset",
            Self::Within => "within",
            Self::Over => "over",
            Self::Unknown => "unknown",
        }
    }

    /// Whether the verdict is an answer rather than an admission.
    pub fn conclusive(self) -> bool {
        !matches!(self, Self::Unknown)
    }

    /// Whether the budget is known to be exceeded. Only `Over` says so;
    /// `Unknown` must never read as "fine".
    pub fn exceeded(self) -> bool {
        matches!(self, Self::Over)
    }
}
