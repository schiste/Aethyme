//! Listing the cached builds.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn list_builds(
    builds_fd: libc::c_int,
    builds_path: &Path,
    device: u64,
    budget: &mut Budget,
) -> Result<(Vec<BuildEntry>, u64), CacheGcFsError> {
    let mut result = Vec::new();
    let mut total_bytes = 0_u64;
    for repository in list_cache_entries(builds_fd, builds_path, device, budget)? {
        let repository_name = utf8_name(&repository, builds_path)?;
        let repository_fd = open_child_directory(builds_fd, &repository, builds_path, device)?;
        let repository_path = builds_path.join(&repository_name);
        for component in
            list_cache_entries(repository_fd.as_raw_fd(), &repository_path, device, budget)?
        {
            let component_name = utf8_name(&component, &repository_path)?;
            let component_fd = open_child_directory(
                repository_fd.as_raw_fd(),
                &component,
                &repository_path,
                device,
            )?;
            let component_path = repository_path.join(&component_name);
            for build in
                list_cache_entries(component_fd.as_raw_fd(), &component_path, device, budget)?
            {
                if is_staging(&build.name) {
                    continue;
                }
                let digest = utf8_name(&build, &component_path)?;
                let build_fd = open_child_directory(
                    component_fd.as_raw_fd(),
                    &build,
                    &component_path,
                    device,
                )?;
                let build_path = component_path.join(&digest);
                let measure = tree_measure(&build_fd, &build_path, &build.stat, device, budget)?;
                let after = fs::stat_at(
                    component_fd.as_raw_fd(),
                    &build.c_name,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
                .map_err(|error| io_error("entry_unreadable", &build_path, error))?;
                verify_same(&build.stat, &after, &build_path)?;
                let last_used_at_ms = last_used_at_ms(build_fd.as_raw_fd(), &build_path)?;
                let key = read_key(build_fd.as_raw_fd(), &build_path)?;
                total_bytes = total_bytes.checked_add(measure.bytes).ok_or_else(|| {
                    CacheGcFsError::new("size_overflow", "host cache byte total overflowed")
                })?;
                result.push(BuildEntry {
                    repository: repository_name.clone(),
                    component: component_name.clone(),
                    digest,
                    bytes: measure.bytes,
                    inodes: measure.inodes,
                    last_used_at_ms,
                    key,
                    identity: identity(&build.stat),
                    path: build_path,
                });
            }
        }
    }
    Ok((result, total_bytes))
}
