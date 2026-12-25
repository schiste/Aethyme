//! Whether Claude Code's cached plugin can reach this install.

use super::*;

/// What to say when Claude Code's cached plugin cannot run the hooks this
/// binary was built to expect. No plugin root means another agent surface (or
/// a direct CLI invocation), so it is intentionally silent.
fn claude_plugin_warning(plugin_root: Option<&std::path::Path>) -> Option<String> {
    let plugin_root = plugin_root?;
    let current = CLAUDE_PLUGIN_HOOK_FILES
        .iter()
        .all(|(relative_path, bundled)| {
            installed_plugin_file_matches(&plugin_root.join(relative_path), bundled)
        });
    if current {
        None
    } else {
        Some(format!(
            "Claude Code's installed Aethyme plugin is missing or has stale hook files. \
             Update it with `{CLAUDE_PLUGIN_REPAIR_COMMAND}`. If Claude reports it is \
             already current, reinstall it with `{CLAUDE_PLUGIN_REINSTALL_COMMAND}`."
        ))
    }
}

// A hook notice must stay cheap even if the plugin installation is damaged.
// Bound reads by the embedded file and never block opening a Unix FIFO.
pub(super) fn installed_plugin_file_matches(path: &std::path::Path, expected: &[u8]) -> bool {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let Ok(file) = options.open(path) else {
        return false;
    };
    let Ok(metadata) = file.metadata() else {
        return false;
    };
    if !metadata.is_file() || metadata.len() != expected.len() as u64 {
        return false;
    }
    let mut installed = Vec::with_capacity(expected.len());
    file.take(expected.len() as u64 + 1)
        .read_to_end(&mut installed)
        .is_ok()
        && installed == expected
}

pub(super) fn claude_plugin_warning_from_root(
    plugin_root: Option<std::ffi::OsString>,
) -> Option<String> {
    let plugin_root = plugin_root.map(PathBuf::from);
    claude_plugin_warning(plugin_root.as_deref())
}
