//! Why a candidate must not be removed.

use super::*;

/// Why a candidate may not be removed right now, checked just before
/// removal; `None` when it may.
pub fn refuse(
    candidate: &Candidate,
    leases: Option<&BTreeSet<(String, String)>>,
    now: u64,
) -> Option<String> {
    if !link_free(&candidate.root, &candidate.relative) {
        return Some("a symbolic link, or not a plain path inside its root".into());
    }
    let path = candidate.path();
    let (entry, child) = candidate
        .relative
        .split_once('/')
        .unwrap_or((candidate.relative.as_str(), ""));
    match super::super::entry_policy(candidate.class, entry) {
        Policy::ReportOnly(why) => return Some(why.into()),
        policy @ (Policy::LruChildren { .. } | Policy::DailyChildren { .. }) => {
            let idle = match ChildRule::of(policy).map(|rule| rule.idle_for(child, now)) {
                Some(Ok(idle)) => idle,
                Some(Err(why)) => return Some(why.into()),
                None => return Some("not evicted child by child".into()),
            };
            let changed = recent_change(&path);
            if changed > candidate.newest_ms || now.saturating_sub(changed) < duration_ms(idle) {
                return Some("used since it was measured".into());
            }
        }
        Policy::ExpireEntry { age } => {
            let changed = recent_change(&path);
            if changed > candidate.newest_ms || now.saturating_sub(changed) <= duration_ms(age) {
                return Some("changed since it was measured".into());
            }
        }
        Policy::GateCache => {
            let mut parts = candidate.relative.splitn(3, '/');
            let (Some(_), Some(repository), Some(key)) = (parts.next(), parts.next(), parts.next())
            else {
                return Some("not a gate cache entry".into());
            };
            match leases {
                None => return Some("the lease registry cannot be read".into()),
                Some(held) if held.contains(&(repository.to_string(), key.to_string())) => {
                    return Some("a live lease holds it".into());
                }
                Some(_) => {}
            }
            // Expired by the artifact max age: a gate that wrote into it
            // since it was measured used it.
            if candidate.reason == Reason::Expired && recent_change(&path) > candidate.newest_ms {
                return Some("used since it was measured".into());
            }
        }
        Policy::RecoveryArchives if candidate.reason == Reason::Expired => {
            // Re-read just before removal: the keep marker, and the age from
            // the manifest only.
            if super::super::keep_marker(&path).exists() {
                return Some("kept by the owner's marker".into());
            }
            // Age alone never destroys work that exists nowhere else: an
            // archive holding unlanded commits or uncommitted changes is kept
            // (and named in advice) until its owner dismisses it or the
            // setting allows it.
            if !candidate.allow_unlanded
                && !super::super::dismiss_marker(&path).exists()
                && let Err(refusal) = archive_landing(&path)
            {
                return Some(match refusal {
                    Refusal::NotLanded(why) => {
                        crate::phase_telemetry::add(
                            "storage_archive_kept_unlanded_at_age",
                            std::time::Duration::ZERO,
                        );
                        format!(
                            "unlanded at its retention age, kept until its owner dismisses it: {why}"
                        )
                    }
                    Refusal::Unproven(why) => {
                        format!("{UNPROVEN_PREFIX} at its retention age, kept: {why}")
                    }
                });
            }
            let meta = super::super::archive_meta(&path);
            let Some(created) = meta.created_ms else {
                return Some("its manifest has no creation time".into());
            };
            // The plan's expiry (configured age and notice) and, re-read
            // from the manifest, its promised minimum retention.
            let promised = created.saturating_add(
                meta.min_retention_ms
                    .unwrap_or(crate::retention::MIN_RECOVERY_ARCHIVE_RETENTION_MS),
            );
            let due = candidate.expires_ms.map(|expires| expires.max(promised));
            if due.is_none_or(|due| now < due) {
                return Some("not expired yet".into());
            }
        }
        Policy::RecoveryArchives => {
            match archive_landing(&path) {
                Ok(()) => {}
                Err(Refusal::NotLanded(why)) => return Some(format!("unlanded: {why}")),
                Err(Refusal::Unproven(why)) => return Some(format!("{UNPROVEN_PREFIX}: {why}")),
            }
            let meta = super::super::archive_meta(&path);
            let retention = meta
                .min_retention_ms
                .unwrap_or(crate::retention::MIN_RECOVERY_ARCHIVE_RETENTION_MS);
            match meta.created_ms {
                Some(created) if now >= created.saturating_add(retention) => {}
                _ => return Some("within its promised minimum retention".into()),
            }
        }
    }
    None
}
