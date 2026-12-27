//! Recognizing what pnpm put in a member's node_modules.

use super::*;

/// Whether `content` (a `.bin` file's bytes) is a package-manager shim that
/// pnpm generated: a POSIX or PowerShell shim starts with `#!`, a Windows
/// `.cmd` shim with `@ECHO off` or `@SETLOCAL`; each names the pnpm store
/// (`node_modules/.pnpm/`, or `node_modules\.pnpm\` in a `.cmd`).
fn is_pnpm_shim(name: &str, content: &[u8]) -> bool {
    let text = String::from_utf8_lossy(content);
    let starts = |prefix: &str| {
        text.get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    };
    let signed = if name.ends_with(".cmd") {
        starts("@ECHO off") || starts("@SETLOCAL")
    } else {
        starts("#!")
    };
    signed && (text.contains("node_modules/.pnpm/") || text.contains("node_modules\\.pnpm\\"))
}

/// The bytes of the regular file at `path`, never following a link and
/// reading at most [`PNPM_BIN_SHIM_MAX_BYTES`]; `None` for a link, a
/// non-regular file, an unreadable one or one over the limit.
pub(super) fn read_shim_bounded(path: &Path) -> Option<Vec<u8>> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    let file = options.open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut content = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(file, PNPM_BIN_SHIM_MAX_BYTES + 1),
        &mut content,
    )
    .ok()?;
    (content.len() as u64 <= PNPM_BIN_SHIM_MAX_BYTES).then_some(content)
}

/// Whether `path` is a pnpm workspace member's `node_modules` and nothing
/// else (fail closed, top level and one level down only, bounded):
///
/// - every entry is a symbolic link, a `.bin` directory, an `@scope`
///   directory, or a tool cache directory (`.vite`, `.vite-temp`,
///   `.cache`; not entered);
/// - `.bin` holds only symbolic links, or regular files that are pnpm's
///   generated shims: at most 64 KiB, starting `#!` (`@ECHO off` for a
///   `.cmd`) and naming `node_modules/.pnpm/`. The shim's own signature
///   proves it; the checkout's top-level `node_modules/.bin` is not
///   consulted, so a member stays provable after the root was stripped;
/// - an `@scope` directory holds only symbolic links;
/// - at least one link points into a pnpm store (`node_modules/.pnpm/`).
///
/// Links are never followed; renaming the directory moves the links, not
/// what they point at. Anything else keeps it as `witness_missing`.
pub(crate) fn pnpm_member_node_modules(path: &Path) -> bool {
    let read = |directory: &Path| -> Option<Vec<std::fs::DirEntry>> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(directory).ok()? {
            entries.push(entry.ok()?);
            if entries.len() > WITNESS_ENTRY_LIMIT {
                return None;
            }
        }
        Some(entries)
    };
    let mut store_link = false;
    let mut link_into_store = |entry: &std::fs::DirEntry| {
        if std::fs::read_link(entry.path()).is_ok_and(|target| {
            let target = target.to_string_lossy();
            target.contains("node_modules/.pnpm/") || target.starts_with(".pnpm/")
        }) {
            store_link = true;
        }
    };
    let Some(entries) = read(path) else {
        return false;
    };
    let mut shim_signature = false;
    let mut tool_cache = false;
    for entry in &entries {
        let Ok(file_type) = entry.file_type() else {
            return false;
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if file_type.is_symlink() {
            link_into_store(entry);
        } else if file_type.is_dir() && name == ".bin" {
            let Some(shims) = read(&entry.path()) else {
                return false;
            };
            for shim in &shims {
                let Ok(shim_type) = shim.file_type() else {
                    return false;
                };
                if shim_type.is_symlink() {
                    continue;
                }
                let shim_name = shim.file_name();
                let is_shim = shim_type.is_file()
                    && shim
                        .metadata()
                        .is_ok_and(|metadata| metadata.len() <= PNPM_BIN_SHIM_MAX_BYTES)
                    && read_shim_bounded(&shim.path()).is_some_and(|content| {
                        is_pnpm_shim(&shim_name.to_string_lossy(), &content)
                    });
                if !is_shim {
                    return false;
                }
                shim_signature = true;
            }
        } else if file_type.is_dir() && PNPM_MEMBER_TOOL_CACHES.contains(&&*name) {
            tool_cache = true;
        } else if file_type.is_dir() && name.starts_with('@') && name.len() > 1 {
            let Some(links) = read(&entry.path()) else {
                return false;
            };
            for link in &links {
                if !link.file_type().is_ok_and(|kind| kind.is_symlink()) {
                    return false;
                }
                link_into_store(link);
            }
        } else {
            return false;
        }
    }
    if store_link {
        if shim_signature {
            crate::phase_telemetry::add(
                "checkout_strip_member_proved_by_shim_signature",
                Duration::ZERO,
            );
        }
        if tool_cache {
            crate::phase_telemetry::add("checkout_strip_member_tool_cache_allowed", Duration::ZERO);
        }
    }
    store_link
}
