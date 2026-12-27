//! Capturing a root set and naming its digest.

use super::*;

#[allow(
    dead_code,
    reason = "root-set inventory bindings are consumed by the staged managed profile path"
)]
impl ManagedStorageRootSetBinding {
    /// Capture a finite set of existing-root bindings in the same path domain
    /// as `ManagedStorageOwner`. The scanner later refuses any absent root.
    /// This records bindings only; it does not fence writers or create an atomic
    /// observation across the selected roots.
    pub(crate) fn capture(
        preparation_cache_root: &Path,
        repository: &str,
        materializations: &[String],
    ) -> Result<Self, HostResourceError> {
        validate_lower_hex_identifier("repository", repository, 64)?;
        if materializations.is_empty() || materializations.len() > ROOT_SET_MAX_ROOTS {
            return Err(managed_storage_refusal(
                "managed_storage_root_set_invalid",
                "managed root set must contain 1..=32 materializations",
            ));
        }

        let mut seen = std::collections::BTreeSet::new();
        let mut roots = Vec::with_capacity(materializations.len());
        for materialization in materializations {
            validate_lower_hex_identifier("materialization", materialization, 12)?;
            if !seen.insert(materialization.as_str()) {
                return Err(managed_storage_refusal(
                    "managed_storage_root_set_overlap",
                    "duplicate materializations would bind the same managed root more than once",
                ));
            }
            roots.push(RootBinding::new(
                preparation_cache_root,
                repository,
                materialization,
            )?);
        }

        let first = roots.first().ok_or_else(|| {
            managed_storage_refusal(
                "managed_storage_root_set_invalid",
                "managed root set cannot be empty",
            )
        })?;
        if roots.iter().any(|root| {
            root.parent() != first.parent()
                || root.parent_identity() != first.parent_identity()
                || root.filesystem_id() != first.filesystem_id()
        }) {
            return Err(managed_storage_refusal(
                "managed_storage_root_set_overlap",
                "all roots must be sibling materializations under the same pinned repository cache directory",
            ));
        }

        roots.sort_by(|left, right| left.root_identity().cmp(right.root_identity()));
        if roots
            .windows(2)
            .any(|pair| pair[0].root_identity() == pair[1].root_identity())
        {
            return Err(managed_storage_refusal(
                "managed_storage_root_set_overlap",
                "distinct materializations resolved to the same path identity",
            ));
        }

        let digest = root_set_binding_digest(repository, &roots);
        Ok(Self {
            repository: repository.to_owned(),
            roots,
            digest,
        })
    }

    pub(crate) fn root_set_digest(&self) -> &str {
        &self.digest
    }

    pub(crate) fn root_count(&self) -> usize {
        self.roots.len()
    }

    pub(in super::super) fn first_materialization(&self) -> Result<&str, HostResourceError> {
        self.roots
            .first()
            .map(|root| root.materialization())
            .ok_or_else(|| {
                managed_storage_refusal(
                    "managed_storage_root_set_invalid",
                    "managed root set cannot be empty",
                )
            })
    }
}
