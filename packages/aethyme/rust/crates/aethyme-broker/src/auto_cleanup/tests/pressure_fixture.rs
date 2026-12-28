//! Scripted memory and load samples for a worker slice.

use super::*;

/// Install a pacer on a fake clock whose pressure signal replays
/// `samples`, repeating the last.
pub(super) fn install_scripted_pacer(
    samples: Vec<crate::gc::unattended_pacing::PressureSample>,
) -> (
    crate::gc::unattended_pacing::UnattendedPacingScope,
    crate::gc::unattended_pacing::FakeClock,
) {
    install_scripted_pacer_at(
        crate::gc::unattended_pacing::UnlinkRate::Limited(1_000),
        samples,
    )
}

/// [`install_scripted_pacer`] at `rate`.
pub(super) fn install_scripted_pacer_at(
    rate: crate::gc::unattended_pacing::UnlinkRate,
    samples: Vec<crate::gc::unattended_pacing::PressureSample>,
) -> (
    crate::gc::unattended_pacing::UnattendedPacingScope,
    crate::gc::unattended_pacing::FakeClock,
) {
    use crate::gc::unattended_pacing::{self, FakeClock, Scripted, UnattendedPacer};
    let clock = FakeClock::new();
    let scope = unattended_pacing::install(UnattendedPacer::new(
        rate,
        Box::new(clock.clone()),
        Box::new(Scripted {
            samples,
            reads: Default::default(),
        }),
    ));
    (scope, clock)
}

pub(super) fn memory_pressure(elevated: bool) -> crate::gc::unattended_pacing::PressureSample {
    crate::gc::unattended_pacing::PressureSample {
        memory_elevated: Some(elevated),
        memory_warning: None,
        load_elevated: Some(false),
    }
}

pub(super) fn load_pressure(elevated: bool) -> crate::gc::unattended_pacing::PressureSample {
    crate::gc::unattended_pacing::PressureSample {
        memory_elevated: Some(false),
        memory_warning: None,
        load_elevated: Some(elevated),
    }
}

/// [`install_scripted_pacer`] with the unlink limiter off, so a removal's
/// charge costs no fake time beyond its pressure checks.
pub(super) fn install_unlimited_scripted_pacer(
    samples: Vec<crate::gc::unattended_pacing::PressureSample>,
) -> (
    crate::gc::unattended_pacing::UnattendedPacingScope,
    crate::gc::unattended_pacing::FakeClock,
) {
    install_scripted_pacer_at(crate::gc::unattended_pacing::UnlinkRate::Unlimited, samples)
}

pub(super) fn memory_and_load_pressure() -> crate::gc::unattended_pacing::PressureSample {
    crate::gc::unattended_pacing::PressureSample {
        memory_elevated: Some(true),
        memory_warning: None,
        load_elevated: Some(true),
    }
}
