//! The inventory of one cache.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn inventory(
    environment_root: &Path,
    deadline: Option<Instant>,
) -> Result<Option<CacheInventory>, CacheGcFsError> {
    inventory_impl(environment_root, deadline, false, true)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn inventory_for_prune(
    environment_root: &Path,
    deadline: Option<Instant>,
    include_templates: bool,
) -> Result<Option<CacheInventory>, CacheGcFsError> {
    inventory_impl(
        environment_root,
        deadline,
        include_templates,
        include_templates,
    )
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn inventory_impl(
    environment_root: &Path,
    deadline: Option<Instant>,
    include_templates: bool,
    collect_template_counts: bool,
) -> Result<Option<CacheInventory>, CacheGcFsError> {
    let mut budget = Budget::new(deadline);
    budget.check()?;
    let Some(cache) = open_cache_root(environment_root)? else {
        return Ok(None);
    };
    budget.check()?;
    let cache_entries = list_entries(cache.fd.as_raw_fd(), &cache.path, cache.device, &mut budget)?;
    for entry in &cache_entries {
        let name = entry.name.to_string_lossy();
        if name == "builds" || name == "templates" {
            continue;
        }
        if fs::file_type(&entry.stat) != libc::S_IFREG {
            return Err(CacheGcFsError::new(
                "unsafe_path",
                format!(
                    "unexpected cache root entry {}",
                    cache.path.join(&entry.name).display()
                ),
            ));
        }
    }
    let builds_fd = optional_directory(cache.fd.as_raw_fd(), &cache.path, "builds", cache.device)?;
    let templates_fd = if include_templates || collect_template_counts {
        optional_directory(cache.fd.as_raw_fd(), &cache.path, "templates", cache.device)?
    } else {
        None
    };
    let (builds, host_total_bytes) = if let Some(fd) = builds_fd {
        list_builds(
            fd.as_raw_fd(),
            &cache.path.join("builds"),
            cache.device,
            &mut budget,
        )?
    } else {
        (Vec::new(), 0)
    };
    let (templates, templates_by_repository) = if let Some(fd) = templates_fd {
        if include_templates {
            list_templates(
                fd.as_raw_fd(),
                &cache.path.join("templates"),
                cache.device,
                &mut budget,
            )?
        } else if collect_template_counts {
            (
                Vec::new(),
                count_templates(
                    fd.as_raw_fd(),
                    &cache.path.join("templates"),
                    cache.device,
                    &mut budget,
                )?,
            )
        } else {
            (Vec::new(), std::collections::BTreeMap::new())
        }
    } else {
        (Vec::new(), std::collections::BTreeMap::new())
    };
    budget.check()?;
    Ok(Some(CacheInventory {
        cache_root: cache.path,
        cache_identity: cache.identity,
        host_total_bytes,
        builds,
        templates,
        templates_by_repository,
    }))
}
