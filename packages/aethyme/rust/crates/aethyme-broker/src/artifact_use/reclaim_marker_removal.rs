//! Reclaiming past exited or leaked producers, which removes their markers.

use super::*;

/// Like [`try_artifact_use_reclaimer`], for the idle strip of an open
/// session: a marker whose producer is proved gone does not block. The proof
/// is the reconcile lane's: a `running` marker with a recorded process
/// identity, whose PID and start token are absent or reused, and whose
/// process group is absent (checked twice). Any other marker blocks as
/// before. Markers are never removed here. Returns the attempt and how many
/// markers were passed this way.
pub(crate) fn try_artifact_use_reclaimer_past_exited_producers(
    primary_root: &Path,
    checkout_root: &Path,
) -> io::Result<(ArtifactUseReclaimTry, usize)> {
    let (attempt, passed, _) = reclaim_past_exited_producers(primary_root, checkout_root, None)?;
    Ok((attempt, passed))
}

/// Like [`try_artifact_use_reclaimer_past_exited_producers`], and also past a
/// `pre_dispatch` marker with no process identity whose file has not changed
/// for `quiet_for`.
///
/// What proves it safe is the exclusive lock (no live producer holds the
/// shared one) together with the caller's own process-use and open-file check
/// under its claim; the marker itself proves nothing. A `pre_dispatch` marker
/// can outlive a child that ran: (a) the broker is SIGKILLed between the
/// spawn and persisting `running`, leaving an orphan child (the process-use
/// check covers it; the quiet window only makes a live orphan unlikely), and
/// (b) `ProcessStartIdentity::capture` fails, so the file stays `pre_dispatch`
/// after a real dispatch. The gate now kills and reaps such a child itself and
/// clears the marker (`finish_reaped_without_identity`); (b) remains the
/// source of markers leaked before that, and of any a supervisor death leaves. The mtime is a
/// heuristic: a forward clock jump, or a restore that keeps mtimes, can pass a
/// marker early, and only the process-use check backs that up. A younger
/// marker still blocks. Markers are never removed here. Returns the attempt,
/// the markers passed as exited producers and the `pre_dispatch` markers
/// passed.
pub(crate) fn try_artifact_use_reclaimer_past_leaked_producers(
    primary_root: &Path,
    checkout_root: &Path,
    quiet_for: Duration,
) -> io::Result<(ArtifactUseReclaimTry, usize, usize)> {
    reclaim_past_exited_producers(primary_root, checkout_root, Some(quiet_for))
}

fn reclaim_past_exited_producers(
    primary_root: &Path,
    checkout_root: &Path,
    quiet_pre_dispatch_for: Option<Duration>,
) -> io::Result<(ArtifactUseReclaimTry, usize, usize)> {
    if !cfg!(unix) {
        return Ok((
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::ProtocolUnavailable),
            0,
            0,
        ));
    }
    let locations = ArtifactUseLocations::resolve(primary_root, checkout_root)?;
    let Some(lock) = locations.try_exclusive_checkout_lock()? else {
        return Ok((
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::Contended),
            0,
            0,
        ));
    };
    locations.require_unchanged()?;
    let (markers, legacy_device_renumbered) = read_marker_inventory(&locations)?;
    locations.require_unchanged()?;
    let mut passed_exited = 0_usize;
    let mut passed_pre_dispatch = 0_usize;
    let mut live: Vec<ArtifactUseMarker> = Vec::new();
    for marker in markers {
        if producer_proved_exited(&marker) {
            passed_exited += 1;
        } else if quiet_pre_dispatch_for
            .is_some_and(|quiet| leaked_pre_dispatch_marker(&locations, &marker, quiet))
        {
            passed_pre_dispatch += 1;
        } else {
            live.push(marker);
        }
    }
    if live.is_empty() {
        Ok((
            ArtifactUseReclaimTry::Acquired(ArtifactUseReclaimer { _lock: lock }),
            passed_exited,
            passed_pre_dispatch,
        ))
    } else {
        Ok((
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::UnknownProducer {
                markers: live,
                legacy_device_renumbered,
            }),
            passed_exited,
            passed_pre_dispatch,
        ))
    }
}

/// Whether `marker` is a `pre_dispatch` marker with no process identity whose
/// file has not been modified for `quiet`. An unreadable or future mtime is
/// not old: the marker blocks.
fn leaked_pre_dispatch_marker(
    locations: &ArtifactUseLocations,
    marker: &ArtifactUseMarker,
    quiet: Duration,
) -> bool {
    if marker.phase != ArtifactUsePhase::PreDispatch || marker.process.is_some() {
        return false;
    }
    let path = locations.marker_dir.join(format!("{}.json", marker.nonce));
    fs::symlink_metadata(&path)
        .ok()
        .filter(|metadata| metadata.file_type().is_file())
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age >= quiet)
}
