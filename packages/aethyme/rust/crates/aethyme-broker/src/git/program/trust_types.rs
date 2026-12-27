//! The resolved program and the verdict on its output.

use super::*;

/// The `git` this process runs, and why it is trusted.
///
/// `Command::new("git")` resolves through the inherited PATH, which on a
/// developer machine is not a neutral place: wrapper scripts that decorate
/// output live there. One observed wrapper appends `ok \u{2713}` to every
/// command, so `git status --porcelain` returns six bytes on a clean
/// repository -- and every dirtiness predicate in the broker answers "dirty",
/// forever, for every checkout on the machine (#176).
///
/// [`parse_porcelain_paths`] already discards decoration a wrapper *adds*
/// (#43). It cannot see what a wrapper *removes*, and a suppressed status
/// line makes a dirty tree read clean -- which would authorize deleting work.
/// So rather than parse harder, find a `git` that does not need parsing
/// around: probe PATH candidates in order and keep the first whose porcelain
/// output on a known-empty repository is actually empty.
pub(in super::super) struct GitProgram {
    /// What to spawn. Always usable: when no candidate proved trustworthy
    /// this is plain `git`, because the majority of git calls here read refs
    /// and commit -- work that a decorating wrapper does not corrupt, and
    /// that a machine with such a wrapper still needs to do.
    pub(in super::super) program: PathBuf,
    pub(in super::super) trust: GitOutputTrust,
    /// The accepted candidate's verdict came from the per-user probe cache
    /// rather than from a probe this process ran. (Rejections ahead of it may
    /// also be cached; a cached rejection only ever skips a candidate.)
    pub(in super::super) verdict_from_cache: bool,
}

/// What this machine's `git` was proven to do with porcelain output.
///
/// Three states, not two, and the third is the point: a probe that could not
/// run proves nothing. Treating "unknown" as "untrustworthy" would refuse to
/// judge a checkout in any sandbox without a writable temporary directory --
/// an environment where nothing is actually wrong. Refusal is reserved for
/// evidence.
#[derive(Debug)]
pub enum GitOutputTrust {
    /// A candidate emitted exactly nothing on a known-empty repository.
    ///
    /// `bypassed` names the candidates ahead of it that were rejected. The
    /// broker is safe once it has an honest git, but the machine is not:
    /// gate commands run through `sh -c` with the caller's PATH, so a wrapper
    /// the broker routed around still breaks them. Carrying the list is what
    /// lets `certify` stay loud about a repaired-for-us-only machine -- and,
    /// since #177, what lets [`sanitized_subprocess_path`] keep the wrapper
    /// out of the gate's PATH instead of only reporting it.
    Undecorated {
        resolved: PathBuf,
        bypassed: Vec<BypassedGit>,
    },
    /// Every candidate that ran decorated its output. This is the wrapper.
    Decorated { detail: String },
    /// No candidate could be probed, so the question stays open.
    Indeterminate { detail: String },
}

/// A `git` on PATH that the probe did not select, and why.
///
/// Structured rather than pre-formatted because the two consumers need
/// different halves of it. `aethyme certify` prints `reason` to an operator.
/// [`sanitized_subprocess_path`] needs `path`, and needs it only for the
/// candidates flagged `dishonest`: a stale PATH entry that could not be
/// executed is not evidence of a wrapper, and removing its directory from a
/// subprocess PATH would take unrelated tools with it.
#[derive(Debug, Clone)]
pub struct BypassedGit {
    /// The rejected `git` itself, absolute.
    pub path: PathBuf,
    /// Operator-facing explanation, already naming `path`.
    pub reason: String,
    /// The probe caught this one rewriting porcelain output or exit codes,
    /// as opposed to merely failing to run.
    pub dishonest: bool,
}

impl std::fmt::Display for BypassedGit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}
