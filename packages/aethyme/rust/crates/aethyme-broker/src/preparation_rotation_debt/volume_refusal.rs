//! Why a volume reproof was refused.

use super::*;

/// A refusal to re-prove renumbered rotation records. Carried inside the
/// `io::Error` so that the recovery entry point counts it exactly once, under
/// its condition, and diagnostic reads elsewhere never count anything.
#[derive(Debug)]
struct DebtVolumeRefusal {
    pub(super) condition: &'static str,
    pub(super) message: String,
}

impl std::fmt::Display for DebtVolumeRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for DebtVolumeRefusal {}

pub(super) fn debt_volume_refusal(condition: &'static str, message: String) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        DebtVolumeRefusal { condition, message },
    )
}

/// The refusal condition carried by `error`, if it is a debt re-proof refusal.
pub(super) fn debt_volume_refusal_condition(error: &io::Error) -> Option<&'static str> {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<DebtVolumeRefusal>())
        .map(|refusal| refusal.condition)
}
