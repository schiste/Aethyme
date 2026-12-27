//! Creating, starting and removing containers.

use super::*;

impl<'a> Job<'a> {
    pub(super) fn remove_container(&self, id: &str, force: bool) -> Result<(), SupervisorError> {
        if self.removal_owned(crate::execution_resources::ObjectKind::Container, id)? {
            let mut args = strings(&["container", "rm"]);
            if force {
                args.push("--force".into())
            }
            args.push(id.into());
            ok(self.cli, &args)?;
        }
        Ok(())
    }

    pub(super) fn create(&mut self, args: &[String]) -> Result<String, SupervisorError> {
        let mut args = args.to_vec();
        let name = if let Some(index) = args.iter().position(|v| v == "--name") {
            args.get(index + 1)
                .ok_or_else(|| SupervisorError::Tampered("container name missing".into()))?
                .clone()
        } else {
            let name = format!("aethyme-{}-import-{}", self.generation, self.next);
            self.next += 1;
            args.splice(2..2, ["--name".into(), name.clone()]);
            name
        };
        if let Some(run) = self.admission.run() {
            run.intent(
                crate::execution_resources::ObjectKind::Container,
                name.clone(),
                self.generation.into(),
            )?;
        }
        let id = ok(self.cli, &args)?;

        if !identity(&id) {
            return Err(SupervisorError::Infrastructure(
                "ambiguous container creation".into(),
            ));
        }
        if let Some(run) = self.admission.run() {
            run.created(
                crate::execution_resources::ObjectKind::Container,
                &name,
                id.clone(),
            )?;
        }
        self.containers.push(id.clone());
        Ok(id)
    }

    pub(super) fn start<F, G>(
        &self,
        id: &str,
        cancel: &AtomicBool,
        authorize: F,
    ) -> Result<(), SupervisorError>
    where
        F: FnOnce() -> Result<G, SupervisorError>,
    {
        if cancel.load(Ordering::SeqCst) {
            return Err(SupervisorError::Cancelled);
        }
        // Freeze takes this lock exclusively. Dispatch and its acknowledgement
        // therefore precede revocation, or fresh authorization refuses start.
        let authority = authorize()?;
        ok(self.cli, &strings(&["container", "start", id]))?;
        drop(authority);
        Ok(())
    }
}
