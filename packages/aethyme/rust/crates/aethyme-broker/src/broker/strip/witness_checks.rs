//! What must be on disk for a directory to count as regenerable.

use super::*;

impl StripKind {
    /// Whether `path` (a real directory) is this tool's output. `Err` is
    /// the keep reason: `witness_missing`, `unexpected_content`, or
    /// `nested_repository` when a `.git` entry sits at its top (a nested
    /// repository or submodule is never regenerable). Reads only the
    /// directory's own top level (bounded) and at most one small file.
    /// `venv_markers` are the file names the repository declares under
    /// `[cleanup] venv_markers` (see [`venv_unexpected_names`]).
    pub(crate) fn witness(self, path: &Path, venv_markers: &[String]) -> Result<(), &'static str> {
        match std::fs::symlink_metadata(path.join(".git")) {
            Ok(_) => return Err("nested_repository"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("witness_missing"),
        }
        let is_file = |name: &str| {
            std::fs::symlink_metadata(path.join(name)).is_ok_and(|metadata| metadata.is_file())
        };
        let is_dir = |name: &str| {
            std::fs::symlink_metadata(path.join(name)).is_ok_and(|metadata| metadata.is_dir())
        };
        let top_names = || top_names(path);
        match self {
            Self::NodeModules => {
                if [".modules.yaml", ".package-lock.json", ".yarn-integrity"]
                    .iter()
                    .any(|&name| is_file(name))
                    || is_dir(".pnpm")
                {
                    Ok(())
                } else {
                    Err("witness_missing")
                }
            }
            Self::PnpmStore => {
                let layout = top_names()?.iter().any(|name| {
                    name.strip_prefix('v')
                        .and_then(|rest| rest.chars().next())
                        .is_some_and(|first| first.is_ascii_digit())
                        && is_dir(name.as_str())
                });
                if layout {
                    Ok(())
                } else {
                    Err("witness_missing")
                }
            }
            Self::Venv => {
                if !is_file("pyvenv.cfg") {
                    return Err("witness_missing");
                }
                if venv_unexpected_names(path, venv_markers)?.is_empty() {
                    Ok(())
                } else {
                    Err("unexpected_content")
                }
            }
            Self::CargoTarget => {
                let mut signature = [0_u8; 43];
                let read = std::fs::File::open(path.join("CACHEDIR.TAG"))
                    .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut signature));
                if is_file("CACHEDIR.TAG") && read.is_ok() && signature == *CACHEDIR_TAG_SIGNATURE {
                    Ok(())
                } else {
                    Err("witness_missing")
                }
            }
        }
    }
}

/// The top-level entry names of `path`, bounded. `Err` is the keep reason.
fn top_names(path: &Path) -> Result<Vec<String>, &'static str> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(path).map_err(|_| "witness_missing")? {
        let entry = entry.map_err(|_| "witness_missing")?;
        names.push(
            entry
                .file_name()
                .into_string()
                .map_err(|_| "unexpected_content")?,
        );
        if names.len() > WITNESS_ENTRY_LIMIT {
            return Err("unexpected_content");
        }
    }
    Ok(names)
}

/// The entries at the top of the virtual environment `path` that are
/// neither its layout ([`VENV_LAYOUT`]) nor a regular file named by
/// [`VENV_TOOL_MARKERS`] or by the repository's `[cleanup] venv_markers`
/// (`declared`): what keeps it as `unexpected_content`. Fails closed: any
/// other file, a dotfile such as `.env` included, or any other directory is
/// someone's content, not the tool's output. Sorted.
pub(crate) fn venv_unexpected_names(
    path: &Path,
    declared: &[String],
) -> Result<Vec<String>, &'static str> {
    let mut unexpected = top_names(path)?
        .into_iter()
        .filter(|name| {
            let marker = VENV_TOOL_MARKERS.contains(&name.as_str())
                || declared.iter().any(|declared| declared == name);
            let accepted = VENV_LAYOUT.contains(&name.as_str())
                || (marker
                    && std::fs::symlink_metadata(path.join(name))
                        .is_ok_and(|metadata| metadata.is_file()));
            !accepted
        })
        .collect::<Vec<_>>();
    unexpected.sort();
    Ok(unexpected)
}
