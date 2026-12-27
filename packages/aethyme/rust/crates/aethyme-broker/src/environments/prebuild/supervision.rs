//! Which repositories the supervisor prebuilds.

use crate::environments::lifecycle::Lifecycle;
use crate::environments::spec::HostEnvironmentsFile;
use std::path::PathBuf;

/// The host file prebuilds compile against.
pub fn host_file() -> Result<HostEnvironmentsFile, String> {
    let (_, loaded) = super::super::load_host_file().map_err(|error| error.to_string())?;
    loaded.value.map_err(|diagnostic| diagnostic.render())
}

/// The repositories the supervisor looks at: every main root with an
/// environment or a recorded prebuild.
pub fn supervised_roots(lifecycle: &Lifecycle) -> std::collections::BTreeSet<PathBuf> {
    let mut roots: std::collections::BTreeSet<PathBuf> = lifecycle
        .store
        .list(None)
        .map(|records| {
            records
                .into_iter()
                .filter_map(|r| r.main_root.map(PathBuf::from))
                .collect()
        })
        .unwrap_or_default();
    roots.extend(
        lifecycle
            .store
            .prebuild_states()
            .unwrap_or_default()
            .into_iter()
            .map(|(_, _, main_root, _)| PathBuf::from(main_root)),
    );
    roots
}
