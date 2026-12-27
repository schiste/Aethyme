//! Volumes, inputs and cleanup of a job.

use super::*;

impl<'a> Job<'a> {
    pub(super) fn volume(
        &mut self,
        role: &str,
        size: Option<u64>,
    ) -> Result<String, SupervisorError> {
        let name = format!("aethyme-{}-{role}", self.generation);
        let mut args = strings(&[
            "volume",
            "create",
            "--driver",
            "local",
            "--label",
            &format!("aethyme.local.generation={}", self.generation),
        ]);
        if let Some(size) = size {
            args.extend(strings(&[
                "--opt",
                "type=tmpfs",
                "--opt",
                "device=tmpfs",
                "--opt",
                &format!(
                    "o=size={size},uid=65534,gid=65534,mode=0755,nr_inodes=16384,nosuid,nodev"
                ),
            ]));
        }
        args.push(name.clone());
        if let Some(run) = self.admission.run() {
            run.intent(
                crate::execution_resources::ObjectKind::Volume,
                name.clone(),
                self.generation.into(),
            )?;
        }
        if ok(self.cli, &args)? != name {
            return Err(SupervisorError::Infrastructure(
                "volume creation identity".into(),
            ));
        }
        if let Some(run) = self.admission.run() {
            run.created(
                crate::execution_resources::ObjectKind::Volume,
                &name,
                name.clone(),
            )?;
        }
        self.volumes.push(name.clone());
        Ok(name)
    }

    pub(super) fn input(
        &mut self,
        image: &str,
        role: &str,
        path: &Path,
        expected: &str,
    ) -> Result<String, SupervisorError> {
        let volume = self.volume(role, None)?;
        // This importer is never started; no image entrypoint or hook executes.
        let id = self.create(&strings(&[
            "container",
            "create",
            "--pull",
            "never",
            "--network",
            "none",
            "--label",
            &format!("aethyme.local.generation={}", self.generation),
            "--mount",
            &format!("type=volume,source={volume},target=/input,volume-nocopy"),
            "--entrypoint",
            "/bin/true",
            image,
        ]))?;
        ok(
            self.cli,
            &strings(&[
                "cp",
                &format!("{}/.", path.display()),
                &format!("{id}:/input"),
            ]),
        )?;
        let tar = call(
            self.cli,
            &strings(&["cp", &format!("{id}:/input/."), "-"]),
            288 * 1024 * 1024,
            Duration::from_secs(60),
        )?;
        if !tar.status.success() {
            return Err(SupervisorError::Infrastructure(
                "input transfer verification failed".into(),
            ));
        }
        let actual = artifact::read(tar.file.path(), 256 * 1024 * 1024, artifact::Purpose::Input)?;
        if actual.manifest.id().as_str() != expected {
            return Err(SupervisorError::Tampered(
                "transferred input differs".into(),
            ));
        }
        self.remove_container(&id, false)?;
        if let Some(run) = self.admission.run() {
            run.removed(crate::execution_resources::ObjectKind::Container, &id)?;
        }
        self.containers.retain(|v| v != &id);
        Ok(volume)
    }

    pub fn cleanup(&mut self) -> Result<(), SupervisorError> {
        // Only exact IDs created by this invocation are stopped. On failure,
        // retain the inventory so a later explicit cleanup can retry safely.
        while let Some(id) = self.containers.last() {
            self.remove_container(id, true)?;
            if let Some(run) = self.admission.run() {
                run.removed(crate::execution_resources::ObjectKind::Container, id)?;
            }
            self.containers.truncate(self.containers.len() - 1);
        }
        while let Some(volume) = self.volumes.last() {
            if self.removal_owned(crate::execution_resources::ObjectKind::Volume, volume)? {
                ok(self.cli, &strings(&["volume", "rm", volume]))?;
            }
            if let Some(run) = self.admission.run() {
                run.removed(crate::execution_resources::ObjectKind::Volume, volume)?;
            }
            self.volumes.truncate(self.volumes.len() - 1);
        }
        Ok(())
    }
}
