//! A job and its capacity.

use super::*;

pub(in super::super) struct Job<'a> {
    pub(super) cli: &'a Connection,
    pub(super) generation: &'a str,
    pub(super) containers: Vec<String>,
    pub(super) volumes: Vec<String>,
    pub(super) admission: crate::execution_resources::Admission<'a>,
    pub(super) next: u32,
}

impl<'a> Job<'a> {
    pub fn new(
        cli: &'a Connection,
        generation: &'a str,
        admission: crate::execution_resources::Admission<'a>,
    ) -> Self {
        Self {
            cli,
            generation,
            containers: vec![],
            volumes: vec![],
            admission,
            next: 0,
        }
    }

    pub(in super::super) fn capacity<F, G>(
        &mut self,
        policy: &crate::execution_resources::ResourcePolicy,
        cancel: &AtomicBool,
        mut authorize: F,
    ) -> Result<(), SupervisorError>
    where
        F: FnMut() -> Result<G, SupervisorError>,
    {
        let info: serde_json::Value = serde_json::from_str(&ok(
            self.cli,
            &strings(&["info", "--format", "{{json .}}"]),
        )?)?;
        if info["ID"].as_str() != Some(&policy.daemon)
            || info["MemTotal"]
                .as_u64()
                .is_none_or(|bytes| bytes < u64::from(policy.memory_mib) * 1024 * 1024)
        {
            return Err(SupervisorError::Infrastructure(
                "daemon memory admission cannot be witnessed".into(),
            ));
        }
        // Only an empty volume owned by this run is mounted. Candidate input
        // volumes use the same default local driver without custom options.
        let volume = self.volume("meter", None)?;
        let limits = ResourceLimits {
            timeout_ms: 10_000,
            memory_bytes: 64 * 1024 * 1024,
            output_bytes: 1024 * 1024,
            pids: 8,
        };
        let mut args = options(
            &format!("aethyme-{}-meter", self.generation),
            &policy.meter_image,
            limits,
        );
        args.extend(strings(&[
            "--label",
            &format!("aethyme.local.generation={}", self.generation),
            "--mount",
            &format!("type=volume,source={volume},target=/meter,readonly,volume-nocopy"),
            &policy.meter_image,
            "--signal=KILL",
            "--kill-after=1s",
            "10s",
            "/usr/bin/df",
            "--output=avail",
            "-B1",
            "/meter",
        ]));
        let id = self.create(&args)?;
        if cancel.load(Ordering::SeqCst) {
            return Err(SupervisorError::Cancelled);
        }
        // The operator pins this immutable capacity-tool image separately from
        // the candidate build image. No source, secrets or expected answers.
        let guard = authorize()?;
        let output = ok(self.cli, &strings(&["container", "start", "--attach", &id]))?;
        drop(guard);
        let available = output
            .lines()
            .last()
            .and_then(|line| line.trim().parse::<u64>().ok())
            .ok_or_else(|| SupervisorError::Infrastructure("daemon disk meter response".into()))?;
        self.remove_container(&id, false)?;
        if let Some(run) = self.admission.run() {
            run.removed(crate::execution_resources::ObjectKind::Container, &id)?;
        }
        self.containers.retain(|value| value != &id);
        if self.removal_owned(crate::execution_resources::ObjectKind::Volume, &volume)? {
            ok(self.cli, &strings(&["volume", "rm", &volume]))?;
        }
        if let Some(run) = self.admission.run() {
            run.removed(crate::execution_resources::ObjectKind::Volume, &volume)?;
        }
        self.volumes.retain(|value| value != &volume);
        if available
            < policy
                .daemon_floor_bytes
                .checked_add(u64::from(policy.disk_mib) * 1024 * 1024)
                .ok_or(SupervisorError::Limit)?
        {
            return Err(SupervisorError::Infrastructure("daemon disk floor".into()));
        }
        Ok(())
    }

    pub(super) fn removal_owned(
        &self,
        kind: crate::execution_resources::ObjectKind,
        id: &str,
    ) -> Result<bool, SupervisorError> {
        let Some(journal) = self.admission.journal() else {
            return Ok(true);
        };
        let object = journal
            .objects
            .iter()
            .find(|o| o.kind == kind && o.id.as_deref() == Some(id))
            .ok_or_else(|| SupervisorError::Tampered("cleanup inventory mismatch".into()))?;
        inspect_owned(self.cli, object, &object.generation)
    }
}

impl Drop for Job<'_> {
    fn drop(&mut self) {
        crate::warn_unrecorded("clean exact Local execution resources", self.cleanup());
    }
}
