//! The `PATH` given to subprocesses when the ambient one wraps Git.

use super::*;

/// PATH for a subprocess the broker spawns on an operator's behalf, with the
/// directory of every `git` the probe caught lying removed.
///
/// [`git_command`] protects this crate's own git calls by resolving one
/// trustworthy binary (#176, #178). It does nothing for gate commands, which
/// run through `sh -c` and resolve `git` -- and `cargo`, and everything else
/// -- through whatever PATH the operator happened to have. A wrapper the
/// broker routed around still corrupts them.
///
/// That matters more than it looks, because of where the verdict lands. A gate
/// whose tools were replaced by a wrapper does not fail as an environment
/// error; it fails like a test failure, and `fail` / `test_failure` is the one
/// combination the tree-hash cache reuses. So the gate inherits a wrong answer
/// and then remembers it against the tree (#177).
///
/// Removing a directory is deliberately blunt: if it held the only copy of a
/// tool the gate needs, the gate now exits 127 and classifies as an
/// environment error, which is loud and is never cached. The failure mode of
/// this repair is the honest one.
///
/// `None` means leave PATH exactly as inherited -- either nothing was proven,
/// or nothing proven needs removing. An untouched PATH is never rebuilt from a
/// probe that concluded nothing.
pub fn sanitized_subprocess_path() -> Option<std::ffi::OsString> {
    let GitOutputTrust::Undecorated { bypassed, .. } = &git_program().trust else {
        return None;
    };
    let remove: std::collections::BTreeSet<PathBuf> = bypassed
        .iter()
        .filter(|entry| entry.dishonest)
        .filter_map(|entry| entry.path.parent().map(Path::to_path_buf))
        .collect();
    if remove.is_empty() {
        return None;
    }
    path_without(&std::env::var_os("PATH")?, &remove)
}

/// `inherited` with every directory in `remove` dropped, preserving order.
///
/// Split out from [`sanitized_subprocess_path`] so the filtering is testable
/// against a constructed PATH: the caller's half depends on a `OnceLock` probe
/// of the real machine, which is exactly the thing a test cannot arrange.
pub(in super::super) fn path_without(
    inherited: &std::ffi::OsStr,
    remove: &std::collections::BTreeSet<PathBuf>,
) -> Option<std::ffi::OsString> {
    let kept: Vec<PathBuf> = std::env::split_paths(inherited)
        .filter(|dir| !absolute_path_dir(dir).is_some_and(|dir| remove.contains(&dir)))
        .collect();
    std::env::join_paths(kept).ok()
}

/// Marks the line [`subprocess_path_note`] writes into a subprocess log.
///
/// Public because the line is aethyme's, not the command's: anything replaying
/// a gate log back to an operator has to be able to tell them apart, or
/// aethyme's own header gets reported as output the gate produced.
pub const SUBPROCESS_PATH_NOTE_PREFIX: &str = "aethyme gate environment: ";

/// What [`sanitized_subprocess_path`] did, for the subprocess's own log.
///
/// Always a line, including when nothing was changed. A gate log that says
/// which git the command will resolve is how a wrapper-corrupted verdict stops
/// being indistinguishable from a real one after the fact; saying nothing when
/// nothing was removed would leave exactly the ambiguity this is for.
pub fn subprocess_path_note() -> String {
    match &git_program().trust {
        GitOutputTrust::Undecorated { resolved, bypassed } => {
            let removed: Vec<String> = bypassed
                .iter()
                .filter(|entry| entry.dishonest)
                .filter_map(|entry| entry.path.parent())
                .map(|dir| dir.display().to_string())
                .collect();
            if removed.is_empty() {
                format!(
                    "aethyme gate environment: git resolves to {}; PATH inherited unchanged\n",
                    resolved.display()
                )
            } else {
                format!(
                    "{SUBPROCESS_PATH_NOTE_PREFIX}git resolves to {}; removed {} from PATH because a git there rewrites output ({})\n",
                    resolved.display(),
                    removed.join(", "),
                    join_reasons(bypassed)
                )
            }
        }
        GitOutputTrust::Decorated { detail } => format!(
            "{SUBPROCESS_PATH_NOTE_PREFIX}WARNING every git on PATH rewrites output, so this gate's tools are not trustworthy and its verdict may not be about the code ({detail})\n"
        ),
        GitOutputTrust::Indeterminate { detail } => format!(
            "{SUBPROCESS_PATH_NOTE_PREFIX}git trust unproven ({detail}); PATH inherited unchanged\n"
        ),
    }
}
