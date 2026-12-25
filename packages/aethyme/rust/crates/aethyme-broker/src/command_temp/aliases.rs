//! Short alias links to run directories.

use super::*;

/// The alias bases, in order: `/tmp`, then the inherited temp folder.
pub(crate) fn alias_bases() -> Vec<PathBuf> {
    let mut bases = vec![PathBuf::from(ALIAS_ROOT)];
    let inherited = std::env::temp_dir();
    if inherited != bases[0] {
        bases.push(inherited);
    }
    bases
}

/// A fresh alias name: six hex digits, spread by process so concurrent
/// brokers rarely collide (a collision is retried).
pub(super) fn alias_name() -> String {
    let nonce = RUN_NONCE.fetch_add(1, Ordering::Relaxed);
    let pid = u64::from(std::process::id());
    let ms = u64::try_from(crate::clock::epoch_ms().max(0)).unwrap_or(0);
    let mixed = pid
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(ms.wrapping_mul(0xBF58_476D_1CE4_E5B9))
        .wrapping_add(nonce.wrapping_mul(0x94D0_49BB_1331_11EB));
    format!("{:06x}", (mixed >> 40) & 0x00ff_ffff)
}

/// A short link to `run` in `<base>/ae<uid>/` for the first base whose
/// private directory is usable and whose actual alias path fits
/// [`TMPDIR_PATH_MAX`], pruning dangling links of the broker's naming first.
pub(super) fn make_alias(bases: &[PathBuf], run: &Path) -> Result<PathBuf, Unavailable> {
    let mut too_long = false;
    // Why the last usable base failed, for the count.
    let mut cause = "no_base";
    for base in bases {
        let container = base.join(format!("ae{}", uid()));
        let name = alias_name();
        if container.join(&name).as_os_str().len() > TMPDIR_PATH_MAX {
            too_long = true;
            continue;
        }
        if let Err(refused) = private_directory(&container) {
            crate::phase_telemetry::add("command_temp_alias_base_refused", Duration::ZERO);
            cause = refused;
            continue;
        }
        prune_dangling_aliases(&container);
        let mut name = name;
        cause = "no_name";
        for _ in 0..CREATE_ATTEMPTS {
            let alias = container.join(&name);
            match std::os::unix::fs::symlink(run, &alias) {
                Ok(()) => return Ok(alias),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    name = alias_name();
                }
                Err(error) => {
                    cause = crate::checkout_trash::errno_cause(&error);
                    break;
                }
            }
        }
    }
    Err(if too_long {
        Unavailable::PathTooLong
    } else {
        Unavailable::Failed(CreateFailure {
            step: "alias",
            cause,
        })
    })
}

/// Remove links of the broker's naming in the private alias container whose
/// target no longer exists (their run was retired, or ended in a broker that
/// was killed). Never a directory or a regular file, never a link that still
/// resolves.
pub(super) fn prune_dangling_aliases(container: &Path) {
    let Ok(listing) = std::fs::read_dir(container) else {
        return;
    };
    for entry in listing.flatten().take(ALIAS_PRUNE_SCAN_MAX) {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let path = entry.path();
        let dangling = is_alias_name(&name)
            && entry.file_type().is_ok_and(|kind| kind.is_symlink())
            && std::fs::metadata(&path)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
        if dangling && std::fs::remove_file(&path).is_ok() {
            crate::phase_telemetry::add("command_temp_alias_pruned", Duration::ZERO);
        }
    }
}
