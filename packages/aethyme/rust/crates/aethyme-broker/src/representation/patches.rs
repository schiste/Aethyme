//! Matching a landed patch.

use super::*;

/// For each candidate, how many of `paths` match in order before the first
/// mismatch: the longest matching prefix, which is all the search compares.
///
/// Only the first path is read for every candidate. The remaining paths are
/// read just for the candidates that matched it, because a mismatch on the
/// first path already fixes the answer at zero. A session's own content on a
/// path it changed is rare on the branch, so this turns a read of every path
/// at every candidate into about one read per candidate. Measured on
/// 2026-11-11, reading every path took 5 to 12 s of a `finish` in a
/// repository with a long default-branch history.
pub(super) fn matching_path_prefixes(
    repo: &GitRepo,
    candidates: &[String],
    paths: &[(&String, &Option<String>)],
) -> Result<Vec<usize>, crate::GitError> {
    let Some(((first_path, first_wanted), rest)) = paths.split_first() else {
        return Ok(vec![0; candidates.len()]);
    };
    #[cfg(test)]
    TEST_LANDING_PATH_READS.with(|reads| reads.set(reads.get() + candidates.len()));
    let first = repo.objects_at_many(
        &candidates
            .iter()
            .map(|candidate| (candidate.as_str(), first_path.as_str()))
            .collect::<Vec<_>>(),
    )?;
    let mut matched = first
        .iter()
        .map(|found| usize::from(found == *first_wanted))
        .collect::<Vec<_>>();
    let survivors = (0..candidates.len())
        .filter(|&index| matched[index] == 1)
        .collect::<Vec<_>>();
    if rest.is_empty() || survivors.is_empty() {
        return Ok(matched);
    }
    #[cfg(test)]
    TEST_LANDING_PATH_READS.with(|reads| reads.set(reads.get() + survivors.len() * rest.len()));
    let found = repo.objects_at_many(
        &survivors
            .iter()
            .flat_map(|&index| {
                rest.iter()
                    .map(move |(path, _)| (candidates[index].as_str(), path.as_str()))
            })
            .collect::<Vec<_>>(),
    )?;
    for (&index, found) in survivors.iter().zip(found.chunks(rest.len())) {
        matched[index] += rest
            .iter()
            .zip(found)
            .take_while(|((_, wanted), found)| *wanted == *found)
            .count();
    }
    Ok(matched)
}

/// The earliest candidate whose history holds a patch-identical copy of every
/// session commit, if there is one. The caller still verifies exact changed-
/// path tree entries before treating the candidate as landed.
///
/// This is the rebase-then-merge case (#408): the same patches applied to a
/// newer base can produce different blobs, so no commit holds the session's
/// exact content, yet `git patch-id --verbatim` agrees for every commit. These
/// conditions make the patch result a complete candidate rather than a likely
/// match; the caller's exact tree-entry check remains required:
///
/// - **every** session commit after the base must be accounted for, either by
///   an equivalent on the branch or by being on the branch itself -- one
///   landed commit out of two is not "landed";
/// - a merge commit in the session has no patch id, and can carry a conflict
///   resolution no patch describes, so it counts only if that merge itself is
///   on the branch;
/// - a single branch commit must have all of them in its history, so the
///   candidate names one fixed commit that could have carried the work.
///
/// [`GitRepo::cherry_marked`] compares the session side against the branch
/// commits since the two diverged, including those reached through a merge's
/// second parent.
#[cfg(test)]
pub(super) fn patch_landing(
    repo: &GitRepo,
    content: &SessionContent,
    branch_tip: &str,
    candidates: &[String],
) -> Result<Option<(String, usize)>, BrokerOpError> {
    patch_landing_cached(
        repo,
        content,
        branch_tip,
        candidates,
        &mut Default::default(),
    )
}

pub(super) fn patch_landing_cached(
    repo: &GitRepo,
    content: &SessionContent,
    branch_tip: &str,
    candidates: &[String],
    patch_cache: &mut crate::git::PatchIdCache,
) -> Result<Option<(String, usize)>, BrokerOpError> {
    let unavailable = |source: crate::GitError| BrokerOpError::RepresentationUnavailable {
        reason: format!(
            "cannot compare patches with {}: {source}",
            short(branch_tip)
        ),
    };
    let session_commits = repo
        .commits_between_oldest(&content.base, &content.head)
        .map_err(unavailable)?;
    if session_commits.is_empty() {
        return Ok(None);
    }
    // Non-merge session commits not on the branch, and whether each has an
    // equivalent there. A session commit missing from this list is a merge,
    // or is on the branch already.
    let paired_marks = repo
        .cherry_marked_both_cached(branch_tip, &content.head, patch_cache)
        .map_err(unavailable)?;
    let unmerged = paired_marks
        .right_only
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    if session_commits
        .iter()
        .any(|commit| unmerged.get(commit) == Some(&false))
    {
        return Ok(None);
    }
    // The branch commits carrying the equivalents, plus every session commit
    // that has none -- which the covering search below then requires to be
    // on the branch itself.
    let mut carriers = paired_marks
        .left_only
        .into_iter()
        .filter_map(|(commit, equivalent)| equivalent.then_some(commit))
        .collect::<Vec<_>>();
    carriers.extend(
        session_commits
            .iter()
            .filter(|commit| !unmerged.contains_key(*commit))
            .cloned(),
    );
    // The earliest candidate descending from (or equal to) every carrier.
    let mut covering: Option<std::collections::BTreeSet<String>> = None;
    for carrier in &carriers {
        let mut reach = repo
            .descendants_towards(carrier, branch_tip)
            .map_err(unavailable)?
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        reach.insert(carrier.clone());
        covering = Some(match covering {
            None => reach,
            Some(previous) => previous.intersection(&reach).cloned().collect(),
        });
    }
    let Some(covering) = covering else {
        return Ok(None);
    };
    Ok(candidates
        .iter()
        .position(|candidate| covering.contains(candidate))
        .map(|position| (candidates[position].clone(), position)))
}
