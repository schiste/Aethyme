use super::*;

pub(super) type ChoiceResult = Result<CopyChoice, (&'static str, String)>;

/// Stable or worktree copy for this caller. With `lenient` (direct mode), an
/// identity failure falls back to the stable copy with a note.
pub fn choose_copy(
    entry: &Entry,
    caller: &Caller,
    checkouts: &dyn Checkouts,
    lenient: bool,
) -> ChoiceResult {
    let stable = |reason: &'static str,
                  session: Option<&Checkout>,
                  stable_root: Option<&Checkout>|
     -> ChoiceResult {
        Ok(CopyChoice {
            kind: CopyKind::Stable,
            reason,
            session_worktree: session.map(|checkout| checkout.root.clone()),
            stable_root: stable_root.map(|checkout| checkout.root.clone()),
            stable_source_identity: None,
            worktree_source_identity: None,
            note: None,
            identity_cache_hits: 0,
        })
    };
    let refuse_worktree = |message: String| -> ChoiceResult { Err(("no_worktree_copy", message)) };
    let anchor = entry.source.as_deref().or(entry.cwd.as_deref());
    let stable_checkout = anchor.and_then(|path| checkouts.checkout(path));
    let Some(session) = checkouts.session_worktree(&caller.cwd) else {
        if caller.from_worktree {
            return refuse_worktree(format!(
                "--from-worktree: {} is not inside a broker session worktree",
                caller.cwd.display()
            ));
        }
        return stable("not_in_session_worktree", None, stable_checkout.as_ref());
    };
    let Some(stable_checkout) = stable_checkout else {
        if caller.from_worktree {
            return refuse_worktree(
                "--from-worktree: the entry's source and cwd are not in a Git checkout, so it has \
                 no worktree copy"
                    .into(),
            );
        }
        return stable("stable_copy_not_in_checkout", Some(&session), None);
    };
    if !stable_checkout.same_repository(&session) {
        if caller.from_worktree {
            return refuse_worktree(format!(
                "--from-worktree: the session worktree {} belongs to another repository than {}",
                session.root.display(),
                stable_checkout.root.display()
            ));
        }
        return stable("other_repository", Some(&session), Some(&stable_checkout));
    }
    let to_worktree = |path: &Path| {
        path.strip_prefix(&stable_checkout.root)
            .map(|relative| session.root.join(relative))
            .ok()
    };
    let worktree_choice =
        |reason: &'static str,
         stable_identity: Option<String>,
         worktree_identity: Option<String>| CopyChoice {
            kind: CopyKind::Worktree,
            reason,
            session_worktree: Some(session.root.clone()),
            stable_root: Some(stable_checkout.root.clone()),
            stable_source_identity: stable_identity,
            worktree_source_identity: worktree_identity,
            note: None,
            identity_cache_hits: 0,
        };
    let anchor_copy = anchor.and_then(to_worktree);
    if caller.from_worktree {
        return match anchor_copy {
            Some(path) if path.exists() => Ok(worktree_choice("requested", None, None)),
            _ => refuse_worktree(format!(
                "--from-worktree: the session worktree {} has no copy of {}",
                session.root.display(),
                anchor
                    .map(Path::display)
                    .map(|shown| shown.to_string())
                    .unwrap_or_default()
            )),
        };
    }
    // A dependency-only branch differs in its lockfiles, not its source.
    let lockfiles_differ = identity::lockfile_digest(&stable_checkout.root)
        != identity::lockfile_digest(&session.root);
    let Some(source) = entry.source.as_deref() else {
        if lockfiles_differ {
            return Ok(worktree_choice("lockfile_differs", None, None));
        }
        return stable("no_source_declared", Some(&session), Some(&stable_checkout));
    };
    let Some(worktree_source) = to_worktree(source).filter(|path| path.exists()) else {
        return stable(
            "worktree_copy_missing",
            Some(&session),
            Some(&stable_checkout),
        );
    };
    // The worktree side is never cached (an unstaged edit changes none of the
    // cache's markers); the stable side only in direct mode.
    let stable_cache = lenient
        .then_some(caller.identity_cache.as_deref())
        .flatten();
    let identities = identity::tree_identity_cached(source, &caller.limits, stable_cache).and_then(
        |stable_identity| {
            identity::tree_identity_cached(&worktree_source, &caller.limits, None)
                .map(|worktree_identity| (stable_identity, worktree_identity))
        },
    );
    let ((stable_identity, stable_hit), (worktree_identity, worktree_hit)) = match identities {
        Ok(identities) => identities,
        Err(message) if lenient => {
            let mut choice = stable(
                "source_identity_failed",
                Some(&session),
                Some(&stable_checkout),
            )?;
            choice.note = Some(format!(
                "could not compare source trees, so the stable copy is used (direct mode \
                 continues): {message}"
            ));
            return Ok(choice);
        }
        Err(message) => return Err(("source_identity_failed", message)),
    };
    let hits = u64::from(stable_hit) + u64::from(worktree_hit);
    let mut choice = if stable_identity != worktree_identity {
        worktree_choice(
            "source_differs",
            Some(stable_identity),
            Some(worktree_identity),
        )
    } else if lockfiles_differ {
        worktree_choice(
            "lockfile_differs",
            Some(stable_identity),
            Some(worktree_identity),
        )
    } else {
        let mut choice = stable("source_identical", Some(&session), Some(&stable_checkout))?;
        choice.stable_source_identity = Some(stable_identity);
        choice.worktree_source_identity = Some(worktree_identity);
        choice
    };
    choice.identity_cache_hits = hits;
    Ok(choice)
}
