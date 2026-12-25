//! Disk headroom for gate runs.

use super::*;

#[derive(Debug, PartialEq, Eq)]
pub(in super::super) struct HeadroomReading {
    pub(in super::super) path: PathBuf,
    pub(in super::super) available: u64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(in super::super) struct GateHeadroom {
    pub(in super::super) bytes: Option<HeadroomReading>,
    pub(in super::super) inodes: Option<HeadroomReading>,
}

pub(in super::super) fn lowest_headroom_with(
    probes: &[PathBuf],
    read: impl Fn(&Path) -> Option<crate::disk_headroom::DiskHeadroom>,
) -> GateHeadroom {
    let mut lowest = GateHeadroom::default();
    for probe in probes {
        let Some(headroom) = read(probe) else {
            continue;
        };
        if lowest
            .bytes
            .as_ref()
            .is_none_or(|current| headroom.bytes < current.available)
        {
            lowest.bytes = Some(HeadroomReading {
                path: probe.clone(),
                available: headroom.bytes,
            });
        }
        if let Some(inodes) = headroom.inodes
            && lowest
                .inodes
                .as_ref()
                .is_none_or(|current| inodes < current.available)
        {
            lowest.inodes = Some(HeadroomReading {
                path: probe.clone(),
                available: inodes,
            });
        }
    }
    lowest
}

/// The advisory for a volume with less free space than a gate needs, or `None`.
///
/// Every retention signal is per repository and none of them can see the
/// volume, which is shared: each enrolled repository can sit inside its own
/// budget while the host has less free space than a gate needs to start. That
/// state used to surface only as an evidence line on the retained-worktree
/// advisory -- "host free space: 2.1 GiB of 8.0 GiB a gate needs to start" --
/// under a `notice` or `warning` about housekeeping, and not at all in a
/// repository with nothing retained, while every gate there refused in 0s.
///
/// So it is its own `blocked` row, derived from the same [`SweepUrgency`] the
/// autonomous sweep escalates on and the same threshold gates refuse at, and it
/// points at what reclaims space everywhere it can be: `gc plan` sizes build
/// output and the gate cache (the refusal's own recovery), and `gc storage
/// plan` covers every repository's broker storage on the host. It does not
/// promise that reclaiming this repository is enough -- the volume is shared.
///
/// Below [`DISK_LOW_WARNING_MULTIPLE`] times the gate threshold the same row
/// appears one band earlier, as `host.disk-low` at `warning`: gates still
/// start, but the margin is one large build. Measured 2026-10-03, a machine
/// went from comfortable to 3.4 GiB free with status silent until the gate
/// threshold, by which point every gate already refused.
///
/// Both bands name `gc reclaim plan`. `gc plan` and `gc sweep` touch only
/// closed sessions; build output in an open session is reachable only through
/// the reviewed `gc reclaim` lane. They name its session-scoped form: agents
/// run the first command, and the whole-root form walked every checkout for
/// 8-16+ minutes on the busiest repository, once per agent that read this.
/// The whole-root form is still available and is now budgeted.
///
/// Unknown headroom does not escalate, for the reason `refusal` fails open: a
/// reading that could not be taken is not evidence of a full disk.
pub(in super::super) fn gate_headroom_advice(
    available_bytes: Option<u64>,
    byte_probe: Option<&Path>,
    available_inodes: Option<u64>,
    inode_probe: Option<&Path>,
    required_bytes: u64,
    required_inodes: u64,
) -> Option<StatusAdvice> {
    let bytes_starved = available_bytes.is_some_and(|available| available < required_bytes);
    let inodes_starved = available_inodes.is_some_and(|available| available < required_inodes);
    let starved = bytes_starved || inodes_starved;
    let warn_below_bytes = required_bytes.saturating_mul(DISK_LOW_WARNING_MULTIPLE);
    let warn_below_inodes = required_inodes.saturating_mul(DISK_LOW_WARNING_MULTIPLE);
    let bytes_low = available_bytes.is_some_and(|available| available < warn_below_bytes);
    let inodes_low = available_inodes.is_some_and(|available| available < warn_below_inodes);
    if !starved && !bytes_low && !inodes_low {
        return None;
    }

    let mut constraints = Vec::new();
    let mut evidence = Vec::new();
    if let Some(available) = available_bytes {
        let volume = byte_probe
            .map(|probe| format!(" on {}", probe.display()))
            .unwrap_or_default();
        constraints.push(format!(
            "{} free{volume}; a gate needs {}",
            crate::disk_headroom::format_gibibytes(available),
            crate::disk_headroom::format_gibibytes(required_bytes)
        ));
        evidence.push(format!("free/required bytes: {available}/{required_bytes}"));
    }
    if let Some(available) = available_inodes {
        let volume = inode_probe
            .map(|probe| format!(" on {}", probe.display()))
            .unwrap_or_default();
        constraints.push(format!(
            "{} free inodes{volume}; a gate needs {} inodes",
            available, required_inodes
        ));
        evidence.push(format!(
            "free/required inodes: {available}/{required_inodes}"
        ));
    }

    let summary = if starved {
        format!(
            "{}; every gate here refuses before running until resources are reclaimed",
            constraints.join("; ")
        )
    } else {
        format!(
            "{}; one large build could stop every gate here",
            constraints.join("; ")
        )
    };
    evidence.push("the volume is shared: other repositories and files on it count too".into());
    evidence.push("gc reclaim plan covers quiet open sessions' build output".into());
    evidence.push(
        "without --session, gc reclaim plan scans the whole root within a budget and lists unmeasured sizes"
            .into(),
    );
    Some(StatusAdvice {
        id: if starved {
            "host.gate-headroom"
        } else {
            "host.disk-low"
        },
        severity: if starved {
            StatusAdviceSeverity::Blocked
        } else {
            StatusAdviceSeverity::Warning
        },
        reason: if starved {
            "the host has less free byte or inode headroom than a gate needs to start"
        } else {
            "the host is close to the byte or inode headroom a gate needs to start"
        },
        summary,
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands: vec![
            "aethyme broker gc reclaim plan --session <id>".into(),
            "aethyme broker gc plan".into(),
            "aethyme broker gc storage plan".into(),
        ],
    })
}

/// Free space below this multiple of the gate threshold raises `host.disk-low`.
pub(in super::super) const DISK_LOW_WARNING_MULTIPLE: u64 = 2;
