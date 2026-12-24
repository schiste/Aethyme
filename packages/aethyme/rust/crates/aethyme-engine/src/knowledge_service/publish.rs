//! `aethyme knowledge publish`: the existing curation path, run in a throwaway
//! isolated clone of the current commit, with only its files brought back.
//! Curation itself, its limits and its refusals are unchanged.
use super::*;
use std::path::PathBuf;
use std::sync::OnceLock;
mod candidate;
mod checkout;
mod copy;
mod pending;
mod previews;
mod render;

/// Where a checkout's clone goes. The broker knows; without it the clone is a
/// private, randomly named directory under the system temporary directory.
static SCRATCH: OnceLock<fn(&Path) -> Option<PathBuf>> = OnceLock::new();

pub fn install(scratch: fn(&Path) -> Option<PathBuf>) {
    let _ = SCRATCH.set(scratch);
}

type Refusal = (&'static str, &'static str);

pub(super) fn command(args: &[String]) -> Value {
    let (mut allowed, mut text, mut confirm) = (false, true, None);
    let mut rest = args[1..].iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--allow-write" => allowed = true,
            "--json" => text = false,
            "--confirm" => match rest.next() {
                Some(digest) => confirm = Some(digest.as_str()),
                None => return error("invalid"),
            },
            _ => return error("invalid"),
        }
    }
    // The same grant curation needs. The repository setting never gives it.
    let granted = switch::explicitly_on(&["AETHYME_KNOWLEDGE_K6", "AETHYME_KNOWLEDGE_K2"]);
    let outcome = if allowed && granted {
        publish(confirm)
    } else {
        Err((
            "denied",
            "Run with --allow-write, AETHYME_KNOWLEDGE_K6=1 and AETHYME_KNOWLEDGE_K2=1.",
        ))
    };
    match outcome {
        Ok(mut reply) => {
            if text {
                reply["result"]["text"] = json!(render::text(&reply["result"]));
            }
            reply
        }
        Err((status, detail)) => {
            let mut reply = error(status);
            reply["detail"] = json!(detail);
            reply
        }
    }
}

fn publish(confirm: Option<&str>) -> Result<Value, Refusal> {
    let _span = crate::phase_spans::span("knowledge_publish");
    let root = std::env::current_dir()
        .and_then(|cwd| cwd.canonicalize())
        .ok()
        .and_then(|cwd| {
            let top = cwd.ancestors().find(|p| p.join(".git").exists());
            top.map(Path::to_path_buf)
        })
        .ok_or(("unavailable", "Run inside a Git checkout."))?;
    // A linked worktree has a `.git` file. A broker-managed main checkout has a
    // directory, fails the isolation rule, and receives no files.
    if root.join(".git").is_dir() && !super::enrollment::isolated(&root) {
        return Err((
            "denied",
            "This is a broker-managed main checkout. Publish from a session worktree.",
        ));
    }
    let scratch = SCRATCH
        .get()
        .and_then(|scratch| scratch(&root))
        .unwrap_or_else(std::env::temp_dir);
    let previews = previews::directory(&root)?;
    let pending = pending::Pending::read(&root)?;
    let clone = checkout::Checkout::of(&root, &scratch, &pending.head)?;
    let base = store::load(&clone.path())
        .map_err(|_| ("unavailable", "The committed catalogue cannot be read."))?;
    if !store::load(&root).is_ok_and(|here| here.revision == base.revision) {
        return Err((
            "stale",
            "The catalogue here differs from the current commit. Commit it (git add -f .aethyme/knowledge) or restore it.",
        ));
    }
    let Some(digest) = confirm else {
        let reply = candidate::build(&clone.path(), &base, &pending.selection)?;
        previews::prune(&previews, None);
        let digest = pending.save(&previews, &base.revision, &reply["result"])?;
        return Ok(candidate::reply(reply, &pending.head, &digest, false));
    };
    let (selection, candidate) = pending.load(&previews, &base.revision, digest)?;
    let reply = candidate::build(&clone.path(), &base, &selection)?;
    if reply["result"]["candidate_revision"] != candidate.as_str() {
        return Err(("stale", "The candidate changed. Preview again."));
    }
    copy::back(
        &clone.path(),
        &root,
        &base.revision,
        &candidate,
        &reply["result"]["selection"],
    )?;
    previews::prune(&previews, Some(digest));
    Ok(candidate::reply(reply, &pending.head, digest, true))
}
