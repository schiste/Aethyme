//! The admission of one run.

use super::*;

/// Production callers can only carry an admitted live run. Profile component
/// tests retain their older isolated schedules without claiming budget evidence.
pub(crate) enum Admission<'a> {
    Bound(&'a mut Run),
    #[cfg(test)]
    ProfileOnly,
}

impl Admission<'_> {
    pub(crate) fn reborrow(&mut self) -> Admission<'_> {
        match self {
            Self::Bound(run) => Admission::Bound(run),
            #[cfg(test)]
            Self::ProfileOnly => Admission::ProfileOnly,
        }
    }

    pub(crate) fn journal(&self) -> Option<&Journal> {
        match self {
            Self::Bound(run) => Some(&run.journal),
            #[cfg(test)]
            Self::ProfileOnly => None,
        }
    }

    pub(crate) fn run(&mut self) -> Option<&mut Run> {
        match self {
            Self::Bound(run) => Some(*run),
            #[cfg(test)]
            Self::ProfileOnly => None,
        }
    }
}
