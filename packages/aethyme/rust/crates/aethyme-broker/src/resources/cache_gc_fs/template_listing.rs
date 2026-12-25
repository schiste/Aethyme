//! Listing the cached templates.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn count_templates(
    templates_fd: libc::c_int,
    templates_path: &Path,
    device: u64,
    budget: &mut Budget,
) -> Result<std::collections::BTreeMap<String, usize>, CacheGcFsError> {
    let mut counts = std::collections::BTreeMap::new();
    for repository in list_cache_entries(templates_fd, templates_path, device, budget)? {
        let repository_name = utf8_name(&repository, templates_path)?;
        let repository_fd =
            open_child_directory(templates_fd, &repository, templates_path, device)?;
        let repository_path = templates_path.join(&repository_name);
        let mut count = 0_usize;
        for component in
            list_cache_entries(repository_fd.as_raw_fd(), &repository_path, device, budget)?
        {
            let component_fd = open_child_directory(
                repository_fd.as_raw_fd(),
                &component,
                &repository_path,
                device,
            )?;
            let component_path = repository_path.join(&component.name);
            for marker in
                list_cache_entries(component_fd.as_raw_fd(), &component_path, device, budget)?
            {
                let marker_path = component_path.join(&marker.name);
                let after = fs::stat_at(
                    component_fd.as_raw_fd(),
                    &marker.c_name,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
                .map_err(|error| io_error("entry_unreadable", &marker_path, error))?;
                verify_same(&marker.stat, &after, &marker_path)?;
                count = count.checked_add(1).ok_or_else(|| {
                    CacheGcFsError::new("size_overflow", "template entry count overflowed")
                })?;
            }
        }
        if count > 0 {
            counts.insert(repository_name, count);
        }
    }
    Ok(counts)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn list_templates(
    templates_fd: libc::c_int,
    templates_path: &Path,
    device: u64,
    budget: &mut Budget,
) -> Result<
    (
        Vec<TemplateEntry>,
        std::collections::BTreeMap<String, usize>,
    ),
    CacheGcFsError,
> {
    let mut entries = Vec::new();
    let mut counts = std::collections::BTreeMap::new();
    let mut total_marker_bytes = 0_usize;
    for repository in list_cache_entries(templates_fd, templates_path, device, budget)? {
        let repository_name = utf8_name(&repository, templates_path)?;
        let repository_fd =
            open_child_directory(templates_fd, &repository, templates_path, device)?;
        let repository_path = templates_path.join(&repository_name);
        let mut count = 0_usize;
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
            let component_stat = fs::fstat(component_fd.as_raw_fd(), &component_path)
                .map_err(|error| io_error("entry_unreadable", &component_path, error))?;
            for marker in
                list_cache_entries(component_fd.as_raw_fd(), &component_path, device, budget)?
            {
                let marker_name = utf8_name(&marker, &component_path)?;
                let marker_path = component_path.join(&marker_name);
                if fs::file_type(&marker.stat) != libc::S_IFREG
                    || !has_bounded_file_size(marker.stat.st_size, MAX_TEMPLATE_MARKER_BYTES)
                {
                    return Err(CacheGcFsError::new(
                        "unsafe_path",
                        format!(
                            "{} is not a bounded regular template marker",
                            marker_path.display()
                        ),
                    ));
                }
                let file =
                    fs::openat_regular(component_fd.as_raw_fd(), &marker.c_name, &marker_path)
                        .map_err(|error| CacheGcFsError::new("unsafe_path", error.to_string()))?;
                let opened = fs::fstat(file.as_raw_fd(), &marker_path)
                    .map_err(|error| io_error("entry_unreadable", &marker_path, error))?;
                verify_same(&marker.stat, &opened, &marker_path)?;
                verify_same_mount(
                    component_fd.as_raw_fd(),
                    &component_path,
                    file.as_raw_fd(),
                    &marker_path,
                )?;
                let mut bytes = Vec::with_capacity(marker.stat.st_size as usize);
                file.take((MAX_TEMPLATE_MARKER_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|error| io_error("metadata_unreadable", &marker_path, error))?;
                if bytes.len() > MAX_TEMPLATE_MARKER_BYTES {
                    return Err(CacheGcFsError::new(
                        "metadata_limit",
                        format!(
                            "{} exceeds the template marker size limit",
                            marker_path.display()
                        ),
                    ));
                }
                total_marker_bytes = total_marker_bytes
                    .checked_add(bytes.len())
                    .filter(|total| *total <= MAX_TEMPLATE_MARKER_TOTAL_BYTES)
                    .ok_or_else(|| {
                        CacheGcFsError::new(
                            "metadata_limit",
                            "template markers exceed the total inventory byte limit",
                        )
                    })?;
                let named_after = fs::stat_at(
                    component_fd.as_raw_fd(),
                    &marker.c_name,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
                .map_err(|error| io_error("metadata_unreadable", &marker_path, error))?;
                verify_same(&marker.stat, &named_after, &marker_path)?;
                budget.check()?;
                count = count.checked_add(1).ok_or_else(|| {
                    CacheGcFsError::new("size_overflow", "template entry count overflowed")
                })?;
                entries.push(TemplateEntry {
                    repository: repository_name.clone(),
                    component: component_name.clone(),
                    marker_name,
                    path: marker_path,
                    bytes,
                    parent_identity: identity(&component_stat),
                    identity: identity(&marker.stat),
                });
            }
        }
        if count > 0 {
            counts.insert(repository_name, count);
        }
    }
    Ok((entries, counts))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn open_template_parent(
    cache: &CacheRoot,
    repository: &str,
    component: &str,
) -> Result<Option<(OwnedFd, libc::stat, PathBuf)>, CacheGcFsError> {
    for name in [repository, component] {
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\0')
        {
            return Err(CacheGcFsError::new(
                "unsafe_path",
                "template marker path is not component-safe",
            ));
        }
    }
    let Some(templates_fd) =
        optional_directory(cache.fd.as_raw_fd(), &cache.path, "templates", cache.device)?
    else {
        return Ok(None);
    };
    let templates_path = cache.path.join("templates");
    let repository_name = CString::new(repository)
        .map_err(|_| CacheGcFsError::new("unsafe_path", "template repository contains NUL"))?;
    let repository_path = templates_path.join(repository);
    let repository_stat = match fs::stat_at(
        templates_fd.as_raw_fd(),
        &repository_name,
        libc::AT_SYMLINK_NOFOLLOW,
    ) {
        Ok(stat) => stat,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error("entry_unreadable", &repository_path, error)),
    };
    let repository_entry = Entry {
        name: OsString::from(repository),
        c_name: repository_name,
        stat: repository_stat,
    };
    let repository_fd = open_child_directory(
        templates_fd.as_raw_fd(),
        &repository_entry,
        &templates_path,
        cache.device,
    )?;
    let component_name = CString::new(component)
        .map_err(|_| CacheGcFsError::new("unsafe_path", "template component contains NUL"))?;
    let component_path = repository_path.join(component);
    let component_stat = match fs::stat_at(
        repository_fd.as_raw_fd(),
        &component_name,
        libc::AT_SYMLINK_NOFOLLOW,
    ) {
        Ok(stat) => stat,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error("entry_unreadable", &component_path, error)),
    };
    let component_entry = Entry {
        name: OsString::from(component),
        c_name: component_name,
        stat: component_stat,
    };
    let component_fd = open_child_directory(
        repository_fd.as_raw_fd(),
        &component_entry,
        &repository_path,
        cache.device,
    )?;
    let opened = fs::fstat(component_fd.as_raw_fd(), &component_path)
        .map_err(|error| io_error("entry_unreadable", &component_path, error))?;
    verify_same(&component_stat, &opened, &component_path)?;
    Ok(Some((component_fd, component_stat, component_path)))
}
