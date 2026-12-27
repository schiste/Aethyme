//! Joining the queue and freezing the members of a batch.

use super::*;

impl Ticket {
    pub(in super::super) fn enqueue(
        main: &Path,
        coordinator: i64,
        member: BatchMember,
        base: &str,
        paths: &[String],
        bypass_cache: bool,
    ) -> Option<Self> {
        if paths.is_empty()
            || paths.len() > MAX_PATHS
            || paths.iter().map(String::len).sum::<usize>() > MAX_PATH_BYTES
        {
            return None;
        }
        let boot_id = crate::host_boot::boot_id()?;
        let session_id = member.session_id;
        let pid = i32::try_from(std::process::id()).ok()?;
        let directory = main.join(".aethyme/run/submit-batch-waiters");
        std::fs::create_dir_all(&directory).ok()?;
        let marker = tempfile::Builder::new()
            .prefix("live-")
            .tempfile_in(&directory)
            .ok()?;
        let mut ticket = Self {
            directory,
            boot_id,
            waiter: Waiter {
                ticket: marker.path().file_name()?.to_str()?.to_owned(),
                pid,
                started: crate::gates::process_start_time(pid)?,
                ready_at: 0,
                coordinator,
                base: base.into(),
                member,
                paths: paths.to_vec(),
                bypass_cache,
            },
            marker: Some(marker),
            registered: Cell::new(false),
            observed: RefCell::default(),
        };
        let ready_at = ticket
            .edit(CLAIM_DEADLINE, true, |state| {
                state.reap(&ticket.directory);
                if state.waiters.len() >= MAX_WAITERS
                    || state.claims.len() >= MAX_WAITERS
                    || state
                        .waiters
                        .iter()
                        .any(|other| other.member.session_id == session_id)
                    || state
                        .claims
                        .iter()
                        .flat_map(|claim| &claim.members)
                        .any(|other| {
                            other.member.session_id == session_id && other.alive(&ticket.directory)
                        })
                {
                    return None;
                }
                let ready_at = host_monotonic_ns();
                if ready_at == 0 {
                    return None;
                }
                let mut waiter = ticket.waiter.clone();
                waiter.ready_at = ready_at;
                state.waiters.push(waiter);
                Some(ready_at)
            })
            .ok()??;
        ticket.waiter.ready_at = ready_at;
        ticket.registered.set(true);
        Some(ticket)
    }

    /// Called after acquiring a real slot. Freeze the eligible requests that
    /// are already on disk, with no grace period for further arrivals.
    pub(in super::super) fn admit(&self, ready_cutoff: u128) -> io::Result<Admission> {
        let admission = self.edit(CLAIM_DEADLINE, false, |state| {
            state.reap(&self.directory);
            if state.claim_for(&self.waiter).is_some() {
                return Admission::Follower;
            }
            let compatible = |other: &&Waiter| {
                other.ready_at <= ready_cutoff
                    && other.coordinator == self.waiter.coordinator
                    && other.base == self.waiter.base
                    && other.bypass_cache == self.waiter.bypass_cache
            };
            let leader = state.waiters.iter().find(|other| **other == self.waiter);
            let coordinator = state
                .waiters
                .iter()
                .filter(compatible)
                .find(|other| other.member.session_id == self.waiter.coordinator);
            let members = match (leader, coordinator) {
                (Some(leader), Some(coordinator)) => {
                    select_members(leader, coordinator, state.waiters.iter().filter(compatible))
                }
                _ => Vec::new(),
            };
            if members.len() < 2 {
                state
                    .waiters
                    .retain(|other| other.ticket != self.waiter.ticket);
                return Admission::Single;
            }
            let request = BatchRequest {
                base: self.waiter.base.clone(),
                members: members.iter().map(|member| member.member.clone()).collect(),
            };
            state.waiters.retain(|other| !members.contains(other));
            state.claims.push(Claim {
                leader: self.waiter.clone(),
                members,
                result: None,
            });
            Admission::Leader(request)
        })?;
        if matches!(admission, Admission::Single) {
            self.registered.set(false);
        }
        Ok(admission)
    }
}
