//! Written approval. The agent shows a numbered question, the owner types the
//! answer, and the prompt hook records it. This trusts the local account: it
//! records what the owner typed and does not authenticate who typed it.
use super::*;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
mod answer;
mod apply;
mod ask;
mod ledger;
pub use answer::answer;
pub use apply::approved;
pub use ask::due;
#[cfg(all(test, unix))]
mod tests;

type Outcome<T> = Result<T, &'static str>;

pub(super) fn command(args: &[String]) -> Value {
    let _span = crate::phase_spans::span("knowledge_written_approval");
    // An answer needs no opt-in: only a question that was asked can take one.
    let answering = matches!(args.first().map(String::as_str), Some("approve" | "reject"));
    if !answering && std::env::var("AETHYME_KNOWLEDGE_K6").as_deref() != Ok("1") {
        return error("unavailable");
    }
    run(args).unwrap_or_else(error)
}

fn run(args: &[String]) -> Outcome<Value> {
    let cwd = std::env::current_dir().map_err(|_| "unavailable")?;
    let line = |flag| -> Outcome<std::path::PathBuf> {
        let bytes = curate::source::git(&cwd, &["rev-parse", "--path-format=absolute", flag])?;
        let text = String::from_utf8(bytes).map_err(|_| "unavailable")?;
        Ok(std::path::PathBuf::from(text.trim_end_matches('\n')))
    };
    let root = line("--show-toplevel")?;
    let common = line("--git-common-dir")?;
    match args {
        [mode, ids @ ..] if mode == "ask" && (1..=3).contains(&ids.len()) => {
            ask::ask(&root, &common, ids)
        }
        [mode, ..] if mode == "approve" || mode == "reject" => answer::command(&common, args),
        [mode] if mode == "apply" => apply::apply(&root, &common),
        _ => Err("invalid"),
    }
}
