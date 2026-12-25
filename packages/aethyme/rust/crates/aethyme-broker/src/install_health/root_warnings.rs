//! Describing other install roots and older running processes.

use super::*;

fn known_install_roots_summary(path_router: Option<&Path>) -> String {
    let roots = known_install_roots(path_router);
    if roots.is_empty() {
        return "none of the known roots has an Aethyme binary entry".into();
    }
    roots
        .iter()
        .map(|root| {
            let mut binaries = Vec::with_capacity(2);
            if root.has_router_entry {
                binaries.push(ROUTER_BINARY);
            }
            if root.has_engine_entry {
                binaries.push(ENGINE_BINARY);
            }
            let selection = if root.selected_by_path {
                "PATH-selected"
            } else {
                "not selected by this PATH"
            };
            format!(
                "{} [{}; {selection}]",
                display_path_bounded(&root.path),
                binaries.join(", ")
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

pub(super) fn running_process_warning(
    running_build_banner: Option<&str>,
    path_router_identity: Option<&str>,
    path_router: Option<&Path>,
) -> Option<String> {
    let running_identity = build_identity(running_build_banner?)?;
    let path_identity = path_router_identity?;
    if running_identity == path_identity {
        return None;
    }
    let running_executable = std::env::current_exe()
        .ok()
        .map(|path| display_path_bounded(&path))
        .unwrap_or_else(|| "unavailable".into());
    let roots = known_install_roots_summary(path_router);
    let path_router_display = path_router
        .map(display_path_bounded)
        .unwrap_or_else(|| "unavailable".into());
    Some(format!(
        "the running Aethyme process uses build {running_identity} at {running_executable}, \
         while PATH selects build {path_identity} at {path_router_display}. A running process keeps \
         its loaded build when PATH or install selectors change; restart the \
         owning agent or supervisor after choosing the intended runtime. Known \
         install roots (direct entries only; \
         alternate binaries are not run): {}",
        roots
    ))
}
