//! Choosing the program to run.

use super::*;

pub(super) fn resolve_git_program() -> GitProgram {
    let _span = crate::phase_telemetry::span("git_program_resolve");
    let fresh = FRESH_GIT_PROBE_REQUIRED.load(Ordering::SeqCst);
    if fresh {
        crate::phase_telemetry::add("git_probe_fresh_forced", Duration::ZERO);
    }
    resolve_git_program_with(
        &path_candidates("git"),
        std::env::var_os("PATH").as_deref(),
        &crate::git_probe_cache::CacheLocation::for_process(),
        fresh,
        porcelain_probe,
    )
}

/// Pick the first candidate that is not a lying wrapper.
///
/// Unless `fresh`, a candidate whose exact key has an unexpired entry in
/// `cache` is decided without probing: a cached acceptance selects it, a
/// cached rejection skips it exactly as a fresh rejection would (fail safe:
/// a skipped candidate is never used). Every other candidate is probed, and
/// the verdict is recorded -- acceptance or rejection -- only if the key did
/// not change while the probe ran. A probe that could not run (`Unusable`)
/// records nothing and drops whatever the cache held for that candidate.
pub(in super::super) fn resolve_git_program_with(
    candidates: &[PathBuf],
    path_env: Option<&std::ffi::OsStr>,
    cache: &crate::git_probe_cache::CacheLocation,
    fresh: bool,
    probe: impl Fn(&Path) -> PorcelainProbe,
) -> GitProgram {
    use crate::git_probe_cache::{self as probe_cache, CachedVerdict};

    let mut dishonest: Vec<BypassedGit> = Vec::new();
    let mut unusable: Vec<BypassedGit> = Vec::new();
    for candidate in candidates.iter().cloned() {
        let key = probe_cache::program_key(&candidate, path_env);
        if !fresh {
            let lookup = match &key {
                Some(key) => probe_cache::lookup(cache, key, std::time::SystemTime::now()),
                None => probe_cache::Lookup::Miss(probe_cache::MissReason::Unkeyable),
            };
            match lookup {
                probe_cache::Lookup::Hit(CachedVerdict::Accepted) => {
                    crate::phase_telemetry::add("git_probe_cache_hit", Duration::ZERO);
                    let mut bypassed = dishonest;
                    bypassed.append(&mut unusable);
                    return GitProgram {
                        program: candidate.clone(),
                        trust: GitOutputTrust::Undecorated {
                            resolved: candidate,
                            bypassed,
                        },
                        verdict_from_cache: true,
                    };
                }
                probe_cache::Lookup::Hit(CachedVerdict::Rejected { reason }) => {
                    crate::phase_telemetry::add("git_probe_cache_hit_rejected", Duration::ZERO);
                    dishonest.push(BypassedGit {
                        reason: format!("{reason} (cached verdict)"),
                        path: candidate,
                        dishonest: true,
                    });
                    continue;
                }
                probe_cache::Lookup::Miss(reason) => {
                    crate::phase_telemetry::add(reason.counter(), Duration::ZERO);
                }
            }
        }
        let verdict = {
            let _span = crate::phase_telemetry::span("git_probe_run");
            probe(&candidate)
        };
        // Record only a verdict about the file that was actually probed.
        let recordable = key
            .clone()
            .filter(|key| probe_cache::program_key(&candidate, path_env).as_ref() == Some(key));
        let rejection = match verdict {
            PorcelainProbe::Undecorated => {
                if let Some(key) = &recordable {
                    probe_cache::record(
                        cache,
                        key,
                        CachedVerdict::Accepted,
                        std::time::SystemTime::now(),
                    );
                }
                let mut bypassed = dishonest;
                bypassed.append(&mut unusable);
                return GitProgram {
                    program: candidate.clone(),
                    trust: GitOutputTrust::Undecorated {
                        resolved: candidate,
                        bypassed,
                    },
                    verdict_from_cache: false,
                };
            }
            PorcelainProbe::Decorated { bytes } => format!(
                "{} emitted {bytes} bytes of porcelain on a clean temporary repository",
                candidate.display()
            ),
            PorcelainProbe::StatusRewritten { detail } => {
                format!("{}: {detail}", candidate.display())
            }
            // PATH routinely holds stale entries, and one that cannot run is
            // not evidence of a wrapper. Keep looking, and remember nothing:
            // a fixed environment recovers on the next process.
            PorcelainProbe::Unusable { reason } => {
                probe_cache::forget(cache, &candidate);
                unusable.push(BypassedGit {
                    reason: format!("{}: {reason}", candidate.display()),
                    path: candidate,
                    dishonest: false,
                });
                continue;
            }
        };
        if let Some(key) = &recordable {
            probe_cache::record(
                cache,
                key,
                CachedVerdict::Rejected {
                    reason: rejection.clone(),
                },
                std::time::SystemTime::now(),
            );
        }
        dishonest.push(BypassedGit {
            reason: rejection,
            path: candidate,
            dishonest: true,
        });
    }
    let trust = if !dishonest.is_empty() {
        GitOutputTrust::Decorated {
            detail: format!(
                "a PATH wrapper is rewriting git output or exit codes ({}); \
                 remove it from PATH, then rerun",
                join_reasons(&dishonest)
            ),
        }
    } else if !unusable.is_empty() {
        GitOutputTrust::Indeterminate {
            detail: format!(
                "no git on PATH could be probed ({})",
                join_reasons(&unusable)
            ),
        }
    } else {
        GitOutputTrust::Indeterminate {
            detail: "git was not found on PATH".to_string(),
        }
    };
    GitProgram {
        program: PathBuf::from("git"),
        trust,
        verdict_from_cache: false,
    }
}
