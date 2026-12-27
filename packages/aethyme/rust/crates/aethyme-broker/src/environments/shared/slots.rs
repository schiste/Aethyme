//! Which slot is serving.

use super::{SERVING_FILE, home, io, other_slot, owner_name};
use crate::environments::compile::EnvironmentOwner;
use crate::environments::lifecycle::{Lifecycle, LifecycleError};
use crate::environments::spec::SharedSpec;

impl Lifecycle {
    /// The serving slot's owner name.
    pub(super) fn serving_owner(&self, repository: &str, spec: &SharedSpec) -> String {
        let first = owner_name(spec);
        let pointer =
            std::fs::read_to_string(home(&self.root, repository, &spec.name).join(SERVING_FILE))
                .unwrap_or_default();
        if pointer.trim() == other_slot(&first) {
            other_slot(&first)
        } else {
            first
        }
    }

    pub(super) fn set_serving(
        &self,
        repository: &str,
        name: &str,
        owner: &str,
    ) -> Result<(), LifecycleError> {
        let directory = home(&self.root, repository, name);
        std::fs::create_dir_all(&directory).map_err(io)?;
        let staging = directory.join(format!("{SERVING_FILE}.next"));
        std::fs::write(&staging, owner).map_err(io)?;
        std::fs::rename(&staging, directory.join(SERVING_FILE)).map_err(io)
    }

    /// Record (or with `None` remove) the alias host `env_id` answers on.
    pub(super) fn set_alias(
        &self,
        env_id: &str,
        alias: Option<&str>,
    ) -> Result<(), LifecycleError> {
        let path = self
            .root
            .join(env_id)
            .join(super::super::routes::ROUTE_ALIAS_FILE);
        match alias {
            Some(alias) => {
                std::fs::create_dir_all(self.root.join(env_id)).map_err(io)?;
                std::fs::write(&path, alias).map_err(io)
            }
            None => match std::fs::remove_file(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(io(error)),
                _ => Ok(()),
            },
        }
    }

    /// The serving slot's environment id for `spec`.
    pub(super) fn serving_env_id(&self, repository: &str, spec: &SharedSpec) -> String {
        super::super::compile::environment_id(
            repository,
            &EnvironmentOwner::Ref {
                name: self.serving_owner(repository, spec),
            },
            &spec.profile,
        )
    }
}
