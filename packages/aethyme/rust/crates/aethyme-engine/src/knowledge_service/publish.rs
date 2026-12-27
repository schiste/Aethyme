//! `aethyme knowledge publish`: the existing curation path, run in a throwaway
//! isolated clone of the current commit, with only its files brought back.
//! Curation itself, its limits and its refusals are unchanged.
use super::*;
use std::path::PathBuf;
use std::sync::OnceLock;
mod candidate;
mod checkout;
mod copy;
mod drift;
mod leftovers;
mod pending;
mod previews;
mod render;
#[cfg(all(test, unix))]
mod tests;

/// Where a checkout's clone goes. The broker knows; without it the clone is a
/// private, randomly named directory under the system temporary directory.
static SCRATCH: OnceLock<fn(&Path) -> Option<PathBuf>> = OnceLock::new();

pub fn install(scratch: fn(&Path) -> Option<PathBuf>) {
    let _ = SCRATCH.set(scratch);
}

type Refusal = (&'static str, &'static str);

pub(super) fn command(args: &[String]) -> Value {
    drop(limits::take());
    let (mut allowed, mut text, mut confirm) = (false, true, None);
    let mut refresh = std::collections::BTreeSet::new();
    let mut rest = args[1..].iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--allow-write" => allowed = true,
            "--json" => text = false,
            "--refresh" => match rest.next() {
                Some(id) => {
                    refresh.insert(id.clone());
                }
                None => return error("invalid"),
            },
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
        publish(confirm, &refresh)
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
            // A named limit says more than the step that met it.
            if reply["detail"].is_null() {
                reply["detail"] = json!(detail);
            }
            reply
        }
    }
}

fn publish(
    confirm: Option<&str>,
    refresh: &std::collections::BTreeSet<String>,
) -> Result<Value, Refusal> {
    if confirm.is_some() && !refresh.is_empty() {
        return Err((
            "invalid",
            "--refresh belongs to the preview; confirm its digest alone.",
        ));
    }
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
    leftovers::sweep(&scratch, &root);
    let previews = previews::directory(&root)?;
    let pending = pending::Pending::read(&root)?;
    let clone = checkout::Checkout::of(&root, &scratch, &pending.head)?;
    let loading = crate::phase_spans::span("knowledge_publish_load");
    let base = store::load(&clone.path())
        .map_err(|_| ("unavailable", "The committed catalogue cannot be read."))?;
    let here = store::load(&root);
    drop(loading);
    // Each file quoted at this commit is read once for the whole command.
    let mut sources = curate::source::Sources::default();
    if !here.is_ok_and(|here| here.revision == base.revision) {
        return Err((
            "stale",
            "The catalogue here differs from the current commit. Commit it (git add -f .aethyme/knowledge) or restore it.",
        ));
    }
    let Some(digest) = confirm else {
        let mut selection = pending.selection.clone();
        let path = clone.path();
        let report = drift::follow(
            &path,
            &base,
            &pending.head,
            &mut selection,
            refresh,
            &mut sources,
        )?;
        let reply = match candidate::build(&path, &base, &selection, &report, &mut sources) {
            // Nothing else to publish, but the held records must still be seen.
            Err(("unchanged", _)) if report["needs_decision"][0].is_object() => {
                return Ok(json!({"schema_version":1,"ok":true,"status":"unchanged",
                    "revision":base.revision,"result":{"preview":true,"commit":pending.head,
                    "diff":[],"moved":[],"needs_decision":report["needs_decision"]}}));
            }
            built => built?,
        };
        previews::prune(&previews, None);
        let digest = pending.save(&previews, &base.revision, &reply["result"])?;
        return Ok(candidate::reply(reply, &pending.head, &digest, false));
    };
    let (selection, report, candidate) = pending.load(&previews, &base.revision, digest)?;
    let path = clone.path();
    let mut reply = candidate::build(&path, &base, &selection, &report, &mut sources)?;
    if reply["result"]["candidate_revision"] != candidate.as_str() {
        return Err(("stale", "The candidate changed. Preview again."));
    }
    let left = copy::back(
        &clone.path(),
        &root,
        &base.revision,
        &candidate,
        &reply["result"]["selection"],
        &pending.input,
        || {},
    )?;
    reply["result"]["unreferenced_shards"] = json!(left);
    previews::prune(&previews, Some(digest));
    Ok(candidate::reply(reply, &pending.head, digest, true))
}
