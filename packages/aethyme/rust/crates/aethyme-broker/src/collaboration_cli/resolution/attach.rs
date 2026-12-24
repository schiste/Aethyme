//! Attaching a resolution.

use super::*;

/// Link a settled, exact request result under current controller authority.
/// The wave API performs both initial and idempotent currentness checks.
pub(in super::super) fn attach(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(
        rest,
        &[
            "--attempt",
            "--request",
            "--object",
            "--target",
            "--issuer",
            "--wave",
            "--version",
        ],
        &[],
    )?;
    let current = CurrentWave::parse(&flags)?;
    let record = request(&flags)?;
    let token = flags.one("--attempt")?;
    let mut store = open(root)?;
    let owner = existing_owner(&mut store, current.target, current.issuer)?;
    let _authority = local_target::authorize(&store, &owner).map_err(target_error)?;
    let wave = local_wave::attach_synthesized_attempt_result(
        &mut store,
        &owner,
        root,
        &current.wave,
        current.version,
        &record,
        token,
        &std::sync::atomic::AtomicBool::new(false),
    )
    .map_err(wave_error)?;
    let result = wave
        .resolution_result
        .as_ref()
        .ok_or_else(|| Failure::domain("state", "attached wave has no retained result".into()))?;
    output(
        "aethyme.collab-resolution-attach/experimental-v0",
        json!({
            "wave_id":wave.id.as_str(),"phase":wave.phase,
            "candidate_snapshot":wave.candidate_snapshot.as_ref().map(SourceSnapshotId::as_str),
            "candidate_commit":wave.candidate_commit.as_ref().map(crate::collaboration_archive::CommitOid::as_str),
            "result":{"record_id":result.id.as_str(),"object_sha256":result.object.hex()},
            "attached_to_wave":true,"requires_fresh_verification":true,
        }),
    )
}
