//! Holding the current conflict wave.

use super::*;

pub(super) struct CurrentWave<'a> {
    pub(super) target: &'a str,
    pub(super) issuer: &'a str,
    pub(super) wave: RecordId,
    pub(super) version: i64,
}

impl<'a> CurrentWave<'a> {
    pub(super) fn parse(flags: &Flags<'a>) -> Result<Self, Failure> {
        Ok(Self {
            target: flags.one("--target")?,
            issuer: flags.one("--issuer")?,
            wave: RecordId::parse(flags.one("--wave")?)
                .map_err(|error| Failure::usage(error.to_string()))?,
            version: version(flags)?,
        })
    }

    pub(super) fn acquire(
        &self,
        store: &mut crate::collaboration_state::CollaborationStore,
        repo: &Path,
        request: &RecordRef,
    ) -> Result<(local_target::ControllerOwner, crate::local_authority::Guard), Failure> {
        let owner = existing_owner(store, self.target, self.issuer)?;
        let guard = local_target::authorize(store, &owner).map_err(target_error)?;
        local_wave::require_current_resolution_request(
            store,
            repo,
            &owner,
            &self.wave,
            self.version,
            request,
        )
        .map_err(wave_error)?;
        Ok((owner, guard))
    }
}
