//! Proving that candidates may be stripped.

use super::*;

/// Prove `candidate` may be stripped; see [`prove_strippable_all`].
#[cfg(test)]
pub(crate) fn prove_strippable(
    worktree: &Path,
    candidate: &StripCandidate,
    deadline: Instant,
) -> Result<(), &'static str> {
    prove_strippable_all(worktree, std::slice::from_ref(candidate), deadline, &[])
        .pop()
        .unwrap_or(Err("probe_failed"))
}

/// The on-disk half of the proof: every component a real directory (no
/// symlink), on the checkout's device, and the tool's witness present.
pub(super) fn prove_on_disk(
    worktree: &Path,
    candidate: &StripCandidate,
    venv_markers: &[String],
) -> Result<(), &'static str> {
    use std::os::unix::fs::MetadataExt;
    let checkout = std::fs::symlink_metadata(worktree).map_err(|_| "checkout_missing")?;
    if !checkout.is_dir() {
        return Err("checkout_missing");
    }
    let mut path = worktree.to_path_buf();
    for part in candidate.relative.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err("not_a_real_directory");
        }
        path.push(part);
        let metadata = std::fs::symlink_metadata(&path).map_err(|_| "not_a_real_directory")?;
        if metadata.file_type().is_symlink() {
            return Err("symlink");
        }
        if !metadata.is_dir() {
            return Err("not_a_real_directory");
        }
        if metadata.dev() != checkout.dev() {
            return Err("crosses_device");
        }
    }
    match candidate.kind.witness(&path, venv_markers) {
        // A workspace member's `node_modules` (never the checkout's own
        // top-level one) carries no package-manager marker of its own:
        // pnpm fills it with links into the top-level store.
        Err("witness_missing")
            if candidate.kind == StripKind::NodeModules
                && candidate.relative.contains('/')
                && pnpm_member_node_modules(&path) =>
        {
            crate::phase_telemetry::add("checkout_strip_witness_pnpm_member", Duration::ZERO);
            Ok(())
        }
        verdict => verdict,
    }
}

/// Prove each of `candidates` may be stripped, cheaply and without
/// recursion: on disk ([`prove_on_disk`]), then Git calling the directory
/// itself ignored and the index holding no file under it, both asked for
/// every remaining candidate at once (two Git calls per checkout, however
/// many candidates). One verdict per candidate, in order; `Err` is the
/// refusal code, and any probe that fails refuses every candidate it was
/// asked about.
pub(crate) fn prove_strippable_all(
    worktree: &Path,
    candidates: &[StripCandidate],
    deadline: Instant,
    venv_markers: &[String],
) -> Vec<Result<(), &'static str>> {
    let _span = crate::phase_telemetry::span("checkout_strip_prove");
    let mut verdicts = candidates
        .iter()
        .map(|candidate| prove_on_disk(worktree, candidate, venv_markers))
        .collect::<Vec<_>>();
    let pending = |verdicts: &[Result<(), &'static str>]| {
        verdicts
            .iter()
            .enumerate()
            .filter(|(_, verdict)| verdict.is_ok())
            .map(|(index, _)| index)
            .collect::<Vec<_>>()
    };
    let records = |stdout: &[u8]| {
        stdout
            .split(|byte| *byte == 0)
            .filter(|record| !record.is_empty())
            .map(<[u8]>::to_vec)
            .collect::<Vec<_>>()
    };
    let asked = pending(verdicts.as_slice());
    if asked.is_empty() {
        return verdicts;
    }
    // The directories themselves, not their contents: Git prints each
    // ignored one it was given, one per line (exit 0), and exits 1 when
    // none is. `-z` needs `--stdin`, so paths are read as lines, unquoted
    // by `core.quotePath=false`; a name Git still quotes (a control
    // character, a quote or a backslash) matches nothing and is kept.
    // `check-ignore` takes plain paths and refuses pathspec magic, so no
    // `--literal-pathspecs` here.
    let mut args = vec![
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.quotePath=false",
        "check-ignore",
        "--",
    ];
    args.extend(
        asked
            .iter()
            .map(|&index| candidates[index].relative.as_str()),
    );
    match git_probe(worktree, &args, deadline) {
        Ok((code @ (0 | 1), stdout)) => {
            let ignored = if code == 0 {
                stdout
                    .split(|byte| *byte == b'\n')
                    .filter(|line| !line.is_empty())
                    .map(<[u8]>::to_vec)
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            for &index in &asked {
                if !ignored
                    .iter()
                    .any(|record| record.as_slice() == candidates[index].relative.as_bytes())
                {
                    verdicts[index] = Err("not_ignored");
                }
            }
        }
        Ok(_) | Err(_) => {
            for &index in &asked {
                verdicts[index] = Err("probe_failed");
            }
            return verdicts;
        }
    }
    let asked = pending(verdicts.as_slice());
    if asked.is_empty() {
        return verdicts;
    }
    // An index read with literal pathspecs: any file named is tracked and
    // under the candidate it names. Never reads the working tree.
    let mut args = vec![
        "--literal-pathspecs",
        "-c",
        "core.fsmonitor=false",
        "ls-files",
        "-z",
        "--",
    ];
    args.extend(
        asked
            .iter()
            .map(|&index| candidates[index].relative.as_str()),
    );
    match git_probe(worktree, &args, deadline) {
        Ok((0, stdout)) => {
            let tracked = records(stdout.as_slice());
            for &index in &asked {
                let directory = candidates[index].relative.as_bytes();
                if tracked.iter().any(|path| {
                    path.as_slice() == directory
                        || (path.starts_with(directory) && path.get(directory.len()) == Some(&b'/'))
                }) {
                    verdicts[index] = Err("holds_tracked");
                }
            }
        }
        Ok(_) | Err(_) => {
            for &index in &asked {
                verdicts[index] = Err("probe_failed");
            }
        }
    }
    verdicts
}
